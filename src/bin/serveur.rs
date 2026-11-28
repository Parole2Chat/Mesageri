// serveur_gui.rs : le « Gestionnaire du serveur » (programme à lancer sur la machine qui héberge).
//
// À quoi ça sert ? Un seul programme peut ouvrir PLUSIEURS salons de discussion en même temps.
//   - un salon = un port TCP (ex. 5000) + un nom + une liste de connectés + une console
//     + un fichier de discussion (discussions/salon_<port>.txt)
//   - les clients (client_gui.rs) se connectent à « IP de cette machine : port du salon »
//
// Comment le programme est découpé (à lire dans cet ordre) :
//   1. LE MOTEUR  (struct Coeur, lancer, gerer_client) : le réseau. Il tourne dans des THREADS
//      (des petits programmes parallèles) : un thread par salon pour accepter les arrivants,
//      et un thread par client connecté pour lire ses messages.
//   2. LA SAUVEGARDE (salons.json) : pour retrouver ses salons au prochain lancement.
//   3. L'INTERFACE (struct App) : la fenêtre Windows 98. Elle ne parle jamais directement au
//      réseau : elle appelle les fonctions du moteur (expulser, annoncer, renommer...).
//
// Protocole texte (une ligne = un message, terminée par un retour à la ligne) :
//   client -> serveur : 1re ligne = le pseudo, ensuite chaque ligne est un message
//   serveur -> client : #SALON nom   le nom du salon (envoyé à l'arrivée et si on le renomme)
//                       #USERS n     le nombre de connectés
//                       #REFUS raison  connexion refusée (pseudo vide, déjà pris...)
//                       #ADMIN texte   annonce de l'administrateur
//                       #EXPULSE       tu as été expulsé
//                       autre texte    un message normal à afficher
//
// Fichiers créés à côté du programme : salons.json (liste des salons), dossier discussions/.

// En version « release » (cargo build --release), pas de fenêtre noire (console) derrière le programme.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::Local;
use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, Painter, Rect, Sense, Ui, UiBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

#[path = "../win98.rs"]
mod win98;
use win98::*;

// Réglages fixes du programme :
//   DOSSIER        : dossier où sont rangés les fichiers de discussion
//   FICHIER_CONFIG : fichier qui retient la liste des salons
//   NOM_DEFAUT / PORT_DEFAUT : valeurs proposées quand on crée un salon
//   ROUGE          : la couleur des annonces de l'administrateur
const DOSSIER: &str = "discussions";
const FICHIER_CONFIG: &str = "salons.json";
const NOM_DEFAUT: &str = "Salon sans nom";
const PORT_DEFAUT: u16 = 5000;
const ROUGE: Color32 = Color32::from_rgb(170, 0, 0);

// ============================================================
//  Le "moteur" d'un salon (tourne dans des threads)
// ============================================================

/// Verrouille un Mutex et donne accès à son contenu.
/// Un Mutex est un « cadenas » : un seul thread à la fois peut lire/modifier la donnée protégée.
/// Si un autre thread a planté en tenant le cadenas (on dit « empoisonné »), on récupère quand même
/// la donnée au lieu de faire planter tout le programme en cascade.
fn verrou<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Un client actuellement connecté au salon.
///   pseudo : son nom affiché
///   flux   : sa connexion réseau (on y écrit pour lui envoyer des lignes)
///   id     : numéro unique, pour retrouver ce client même si deux personnes ont eu le même pseudo avant
struct Client {
    pseudo: String,
    flux: TcpStream,
    id: u64,
}

/// Le « cœur » d'un salon : tout ce qui est partagé entre les threads.
/// On le met dans un Arc (compteur de références) pour que plusieurs threads le possèdent en même temps.
/// Chaque champ modifiable est protégé par un Mutex (ou un Atomic pour un simple nombre / booléen).
struct Coeur {
    port: u16,
    nom: Mutex<String>,
    clients: Mutex<Vec<Client>>,
    journal: Mutex<Vec<String>>, // la "console" du salon
    stop: AtomicBool,
    prochain_id: AtomicU64,
    fichier: PathBuf, // la discussion, en .txt
    ecriture: Mutex<()>,
}

impl Coeur {
    /// Crée un salon vide (pas encore ouvert sur le réseau : c'est `lancer` qui le fait).
    fn nouveau(port: u16, nom: String) -> Arc<Coeur> {
        Arc::new(Coeur {
            port,
            nom: Mutex::new(nom),
            clients: Mutex::new(Vec::new()),
            journal: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            prochain_id: AtomicU64::new(1),
            fichier: PathBuf::from(DOSSIER).join(format!("salon_{}.txt", port)),
            ecriture: Mutex::new(()),
        })
    }

    /// Ajoute une ligne horodatée à la console du salon (ce qu'on voyait avant dans le terminal).
    /// Au-delà de 2000 lignes, on supprime les 500 plus anciennes pour ne pas remplir la mémoire.
    fn log(&self, texte: impl AsRef<str>) {
        let ligne = format!("[{}] {}", Local::now().format("%H:%M:%S"), texte.as_ref());
        let mut j = verrou(&self.journal);
        j.push(ligne);
        if j.len() > 2000 {
            j.drain(0..500);
        }
    }

    /// Écrit une ligne dans le fichier de discussion du salon (avec date et heure complètes).
    /// Le verrou `ecriture` empêche deux threads d'écrire en même temps et de mélanger leurs lignes.
    fn archiver(&self, texte: &str) {
        let _g = verrou(&self.ecriture);
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.fichier) {
            let _ = writeln!(f, "[{}] {}", Local::now().format("%d/%m/%Y %H:%M:%S"), texte);
        }
    }

    /// Taille du fichier de discussion en octets (0 s'il n'existe pas encore).
    fn taille(&self) -> u64 {
        fs::metadata(&self.fichier).map(|m| m.len()).unwrap_or(0)
    }

    /// La liste des pseudos des connectés (copiée, pour libérer le verrou tout de suite).
    fn pseudos(&self) -> Vec<String> {
        verrou(&self.clients).iter().map(|c| c.pseudo.clone()).collect()
    }

    /// Envoie une ligne à tous les clients du salon, sauf à `sauf` (en général l'auteur du message,
    /// qui voit déjà son texte à l'écran). `let _ =` : si l'envoi échoue chez un client, on l'ignore ;
    /// son propre thread détectera la coupure.
    fn diffuser(&self, sauf: Option<&str>, texte: &str) {
        let mut liste = verrou(&self.clients);
        for c in liste.iter_mut() {
            if Some(c.pseudo.as_str()) != sauf {
                let _ = writeln!(c.flux, "{}", texte);
            }
        }
    }

    /// Envoie « #USERS n » à tout le monde : les clients mettent à jour leur compteur de connectés.
    fn envoyer_compteur(&self) {
        let mut liste = verrou(&self.clients);
        let n = liste.len();
        for c in liste.iter_mut() {
            let _ = writeln!(c.flux, "#USERS {}", n);
        }
    }

    // Les actions suivantes sont déclenchées par les boutons du gestionnaire.
    // ----- actions d'administration -----

    /// Expulse un client : on le retire de la liste, on lui envoie « #EXPULSE », puis on coupe la connexion.
    /// On attend 1 seconde avant la coupure définitive pour laisser au client le temps de lire le message.
    fn expulser(&self, pseudo: &str) {
        // On retire le client dans un petit bloc { ... } : le verrou est relâché dès la fin du bloc,
        // pour ne pas bloquer les autres threads pendant les envois qui suivent.
        let retire = {
            let mut liste = verrou(&self.clients);
            liste
                .iter()
                .position(|c| c.pseudo == pseudo)
                .map(|i| liste.remove(i))
        };
        if let Some(mut c) = retire {
            let _ = writeln!(c.flux, "#EXPULSE");
            let _ = c.flux.shutdown(Shutdown::Write);
            // coupe pour de bon après 1 s si le client ne s'est pas fermé tout seul
            // Un thread jetable : il dort 1 s puis ferme la connexion des deux côtés.
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(1));
                let _ = c.flux.shutdown(Shutdown::Both);
            });
            self.log(format!("{} a été expulsé par l'administrateur", pseudo));
            let msg = format!("*** {} a été expulsé ***", pseudo);
            self.archiver(&msg);
            self.diffuser(None, &msg);
            self.envoyer_compteur();
        }
    }

    /// Annonce de l'administrateur : « #ADMIN texte » à tous (le client l'affiche en rouge), puis console + fichier.
    fn annoncer(&self, texte: &str) {
        self.diffuser(None, &format!("#ADMIN {}", texte));
        self.log(format!("ADMINISTRATEUR : {}", texte));
        self.archiver(&format!("ADMINISTRATEUR : {}", texte));
    }

    /// Change le nom du salon et prévient tous les connectés (« #SALON nouveau nom »).
    /// `std::mem::replace` met le nouveau nom et nous rend l'ancien, pour l'écrire dans la console.
    fn renommer(&self, nouveau: &str) {
        let ancien = std::mem::replace(&mut *verrou(&self.nom), nouveau.to_string());
        self.diffuser(None, &format!("#SALON {}", nouveau));
        self.log(format!("Salon renommé : « {} » devient « {} »", ancien, nouveau));
        self.archiver(&format!("*** Salon renommé : {} -> {} ***", ancien, nouveau));
    }

    /// Vide le fichier de discussion (File::create recrée un fichier vide au même endroit).
    fn nettoyer(&self) {
        {
            let _g = verrou(&self.ecriture);
            let _ = fs::File::create(&self.fichier); // vide le fichier
        }
        self.log("Historique de la discussion effacé");
    }

    /// Ferme le salon : `stop` passe à true (le thread d'acceptation s'arrête et libère le port),
    /// puis on coupe la connexion de chaque client.
    fn fermer(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let clients: Vec<Client> = verrou(&self.clients).drain(..).collect();
        for c in clients {
            let _ = c.flux.shutdown(Shutdown::Both);
        }
        self.log("Salon fermé");
    }
}

/// Ouvre le port du salon et démarre le thread qui accepte les nouveaux clients.
/// Renvoie une erreur lisible si le port est déjà pris (autre programme, ou même salon déjà ouvert).
fn lancer(coeur: &Arc<Coeur>) -> Result<(), String> {
    // « 0.0.0.0 » = écouter sur TOUTES les cartes réseau de la machine (nécessaire pour que les autres PC puissent se connecter).
    let listener = TcpListener::bind(("0.0.0.0", coeur.port)).map_err(|e| {
        format!(
            "Impossible d'ouvrir le port {} : {}\nIl est peut-être déjà utilisé par un autre programme.",
            coeur.port, e
        )
    })?;
    // Mode « non bloquant » : `accept` ne reste pas figé en attendant quelqu'un, il répond tout de suite
    // « personne pour l'instant » (WouldBlock). Ça permet de vérifier régulièrement `stop`.
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    coeur.log(format!("Salon « {} » ouvert", verrou(&coeur.nom)));
    coeur.log(format!("- Port : {}", coeur.port));

    let c = Arc::clone(coeur);
    thread::spawn(move || {
        // on scrute le port toutes les 100 ms pour pouvoir s'arrêter quand `stop` passe à true
        while !c.stop.load(Ordering::SeqCst) {
            match listener.accept() {
                // Quelqu'un se connecte : on lui dédie un nouveau thread (gerer_client), le salon continue d'accepter les suivants.
                Ok((flux, adresse)) => {
                    let _ = flux.set_nonblocking(false);
                    c.log(format!("Nouvelle connexion : {}", adresse));
                    let c2 = Arc::clone(&c);
                    thread::spawn(move || gerer_client(c2, flux));
                }
                // Personne en attente : on patiente 100 ms pour ne pas faire tourner le processeur à vide.
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    c.log(format!("Erreur d'acceptation : {}", e));
                    thread::sleep(Duration::from_millis(500));
                }
            }
        }
        // `listener` est détruit ici : le port est libéré
    });
    Ok(())
}

/// S'occupe d'UN client, du début à la fin (tourne dans son propre thread) :
///   1. lit son pseudo (1re ligne, 10 s maximum)
///   2. vérifie le pseudo et l'inscrit dans la liste, ou le refuse
///   3. lit ses messages ligne par ligne et les diffuse aux autres
///   4. quand il part, le retire de la liste et prévient les autres
fn gerer_client(coeur: Arc<Coeur>, flux: TcpStream) {
    // try_clone : une 2e « poignée » sur la même connexion, une pour lire (BufReader), une pour écrire.
    let mut lecteur = match flux.try_clone() {
        Ok(f) => BufReader::new(f),
        Err(_) => return,
    };

    // 1re ligne = le pseudo (10 s maximum pour l'envoyer)
    let _ = flux.set_read_timeout(Some(Duration::from_secs(10)));
    let mut pseudo = String::new();
    match lecteur.read_line(&mut pseudo) {
        Ok(n) if n > 0 => {}
        _ => {
            coeur.log("Connexion abandonnée avant d'avoir donné un pseudo");
            return;
        }
    }
    let _ = flux.set_read_timeout(None);
    // trim() enlève les espaces et le retour à la ligne autour du pseudo.
    let pseudo = pseudo.trim().to_string();

    let copie = match flux.try_clone() {
        Ok(f) => f,
        Err(_) => return,
    };
    let id = coeur.prochain_id.fetch_add(1, Ordering::SeqCst);

    // Vérification du pseudo ET inscription dans la liste sous un seul verrou
    // ATTENTION, passage délicat : la vérification du pseudo ET son inscription dans la liste se font
    // sous UN SEUL verrou. Sinon, deux personnes arrivant en même temps avec le même pseudo
    // pourraient toutes les deux passer la vérification avant que l'une des deux soit inscrite.
    let refus: Option<String> = {
        let mut liste = verrou(&coeur.clients);
        if pseudo.is_empty() {
            Some("Le pseudo ne peut pas être vide.".to_string())
        // Un pseudo commençant par # est interdit : il pourrait être pris pour une commande du protocole (#ADMIN, #USERS...).
        } else if pseudo.starts_with('#') {
            Some("Le pseudo ne peut pas commencer par #.".to_string())
        } else if liste
            .iter()
            // Comparaison sans tenir compte des majuscules : « Léo » et « léo » sont le même pseudo.
            .any(|c| c.pseudo.to_lowercase() == pseudo.to_lowercase())
        {
            Some(format!("Le pseudo « {} » est déjà utilisé dans ce salon.", pseudo))
        } else {
            let nom = verrou(&coeur.nom).clone();
            // Pseudo accepté : on envoie le nom du salon. C'est le signal « bienvenue » que le client attend.
            let _ = (&flux).write_all(format!("#SALON {}\n", nom).as_bytes());
            liste.push(Client {
                pseudo: pseudo.clone(),
                flux: copie,
                id,
            });
            None
        }
    };

    // Pseudo refusé : on explique pourquoi (#REFUS), puis on coupe.
    if let Some(raison) = refus {
        coeur.log(format!("Connexion refusée ({:?}) : {}", pseudo, raison));
        let _ = (&flux).write_all(format!("#REFUS {}\n", raison).as_bytes());
        let _ = flux.shutdown(Shutdown::Both);
        return;
    }

    coeur.log(format!("{} a rejoint le salon", pseudo));
    let annonce = format!("*** {} a rejoint le chat ***", pseudo);
    coeur.archiver(&annonce);
    coeur.diffuser(Some(&pseudo), &annonce);
    coeur.envoyer_compteur();

    // Boucle principale du client : chaque ligne reçue est un message.
    // La boucle se termine quand la connexion se coupe (Err) ou que le client ferme.
    for ligne in lecteur.lines() {
        match ligne {
            Ok(texte) => {
                if texte.trim().is_empty() {
                    continue;
                }
                let msg = format!("{} : {}", pseudo, texte);
                coeur.log(&msg);
                coeur.archiver(&msg);
                coeur.diffuser(Some(&pseudo), &msg);
            }
            // Erreur de lecture = le client est parti ou a été coupé : on sort de la boucle.
            Err(_) => break,
        }
    }

    // Départ : seulement si on est encore dans la liste (sinon on a été expulsé / le salon est fermé)
    // Départ : on ne prévient les autres que si le client est ENCORE dans la liste.
    // S'il n'y est plus, c'est qu'il a été expulsé (expulser s'en est déjà occupé) ou que le salon a été fermé.
    let retire = {
        let mut liste = verrou(&coeur.clients);
        match liste.iter().position(|c| c.id == id) {
            Some(i) => {
                liste.remove(i);
                true
            }
            None => false,
        }
    };
    if retire {
        coeur.log(format!("{} s'est déconnecté", pseudo));
        let msg = format!("*** {} est parti ***", pseudo);
        coeur.archiver(&msg);
        coeur.diffuser(None, &msg);
        coeur.envoyer_compteur();
    }
}

// ============================================================
//  Sauvegarde de la liste des salons (salons.json)
// ============================================================

#[derive(Serialize, Deserialize, Clone)]
/// Ce qu'on retient d'un salon dans salons.json : juste son port et son nom.
struct SalonConf {
    port: u16,
    nom: String,
}

#[derive(Serialize, Deserialize, Default)]
/// Le contenu de salons.json. `#[serde(default)]` : si la liste manque dans le fichier, on part d'une liste vide
/// plutôt que de planter.
struct Config {
    #[serde(default)]
    salons: Vec<SalonConf>,
}

/// Lit salons.json au démarrage. Renvoie la configuration + un éventuel message d'avertissement.
///   - fichier absent       : normal au 1er lancement, liste vide
///   - fichier illisible    : on le renomme en salons.json.abime (pour ne rien perdre) et on repart de zéro
///   - autre erreur de lecture : liste vide + avertissement
fn charger_config() -> (Config, Option<String>) {
    match fs::read_to_string(FICHIER_CONFIG) {
        Ok(t) => match serde_json::from_str::<Config>(&t) {
            Ok(c) => (c, None),
            Err(e) => {
                let _ = fs::rename(FICHIER_CONFIG, "salons.json.abime");
                (
                    Config::default(),
                    Some(format!(
                        "{} illisible ({}). Copie gardée dans salons.json.abime.",
                        FICHIER_CONFIG, e
                    )),
                )
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (
            Config::default(),
            Some(format!("Lecture de {} impossible : {}", FICHIER_CONFIG, e)),
        ),
    }
}

/// Écrit la liste des salons ouverts dans salons.json (appelée après chaque ajout, suppression ou renommage).
fn sauver_config(salons: &[Arc<Coeur>]) -> Result<(), String> {
    let conf = Config {
        salons: salons
            .iter()
            .map(|s| SalonConf {
                port: s.port,
                nom: verrou(&s.nom).clone(),
            })
            .collect(),
    };
    let texte = serde_json::to_string_pretty(&conf).map_err(|e| e.to_string())?;
    fs::write(FICHIER_CONFIG, texte)
        .map_err(|e| format!("Enregistrement de {} impossible : {}", FICHIER_CONFIG, e))
}

/// Trouve l'adresse IP de cette machine sur le réseau local (c'est celle à donner aux clients).
/// Astuce : on « connecte » une socket UDP vers une adresse quelconque ; aucun paquet n'est envoyé,
/// mais le système choisit alors la carte réseau à utiliser, et on lit notre propre adresse dessus.
/// Ça marche même sans Internet si l'une des adresses de secours (192.168.1.1, 10.0.0.1) est joignable.
fn ip_locale() -> Option<IpAddr> {
    for cible in ["8.8.8.8:80", "192.168.1.1:80", "10.0.0.1:80"] {
        if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
            if socket.connect(cible).is_ok() {
                if let Ok(adresse) = socket.local_addr() {
                    if !adresse.ip().is_unspecified() {
                        return Some(adresse.ip());
                    }
                }
            }
        }
    }
    None
}

/// Écrit une taille de façon lisible : « 357 o », « 1,5 Kio », « 2,3 Mio » (virgule à la française).
fn format_taille(o: u64) -> String {
    if o < 1024 {
        format!("{} o", o)
    } else if o < 1024 * 1024 {
        format!("{:.1} Kio", o as f64 / 1024.0).replace('.', ",")
    } else {
        format!("{:.1} Mio", o as f64 / (1024.0 * 1024.0)).replace('.', ",")
    }
}

// ============================================================
//  L'interface
// ============================================================

/// Une « photo » d'un salon à un instant donné, pour dessiner une image de la fenêtre.
/// On la prend une fois par image : ainsi on ne garde les verrous que très peu de temps.
struct Vue {
    port: u16,
    nom: String,
    pseudos: Vec<String>,
    taille: u64,
}

#[derive(Clone, PartialEq)]
/// Ce qui est sélectionné dans l'arbre (la ligne en bleu). Chaque variante garde le port du salon concerné.
///   Aucune / Salon / Connectes (ligne « Connecté : N ») / Utilisateur (un pseudo) / Taille
enum Sel {
    Aucune,
    Salon(u16),
    Connectes(u16),
    Utilisateur(u16, String),
    Taille(u16),
}

impl Sel {
    /// Le port du salon de la sélection (None si rien n'est sélectionné). Sert à activer les boutons.
    fn port(&self) -> Option<u16> {
        match self {
            Sel::Aucune => None,
            Sel::Salon(p) | Sel::Connectes(p) | Sel::Taille(p) | Sel::Utilisateur(p, _) => Some(*p),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
/// Ce que l'utilisateur vient de demander (bouton ou menu).
/// On ne l'exécute pas tout de suite : on la note, puis `executer` la traite une fois l'image dessinée.
enum Action {
    Aucune,
    Ajouter,
    Supprimer,
    Renommer,
    Expulser,
    Annonce,
    Nettoyer,
    Quitter,
    OuvrirDossier,
}

#[derive(Clone, Copy, PartialEq)]
/// Quelle petite fenêtre (boîte de dialogue) est ouverte en ce moment, s'il y en a une.
enum Dialogue {
    Aucun,
    Ajout,
    Renommer,
    Supprimer,
    Annonce,
    Nettoyer,
}

/// L'état de toute l'application : tout ce dont la fenêtre a besoin pour se redessiner.
/// (egui redessine l'écran en entier à chaque image : il faut donc tout garder ici.)
struct App {
    salons: Vec<Arc<Coeur>>,
    ip: String,
    selection: Sel,
    repliees: HashSet<u16>,
    users_ouverts: HashSet<u16>,
    // Position de défilement de l'arbre et de la console (en pixels) ; `console_collee` = la console suit les nouvelles lignes.
    defil_arbre: f32,
    defil_console: f32,
    console_collee: bool,
    console_port: Option<u16>,
    journal_general: Vec<String>,
    menu_ouvert: Option<usize>,
    dialogue: Dialogue,
    champ_nom: String,
    champ_port: String,
    champ_texte: String,
    dialogue_erreur: String,
    focus_dialogue: bool, // true = le 1er champ du dialogue prend le focus à l'ouverture
}

/// Ajoute l'heure « [14:03:25] » devant un texte (pour le journal général).
fn horodater(t: &str) -> String {
    format!("[{}] {}", Local::now().format("%H:%M:%S"), t)
}

impl App {
    /// Prépare l'application au démarrage : crée le dossier de discussions, lit salons.json,
    /// cherche l'IP de la machine et ROUVRE les salons de la dernière fois.
    fn nouveau() -> Self {
        let _ = fs::create_dir_all(DOSSIER);
        let (config, avertissement) = charger_config();
        let mut app = App {
            salons: Vec::new(),
            ip: ip_locale()
                .map(|i| i.to_string())
                .unwrap_or_else(|| "introuvable".to_string()),
            selection: Sel::Aucune,
            repliees: HashSet::new(),
            users_ouverts: HashSet::new(),
            defil_arbre: 0.0,
            defil_console: 0.0,
            console_collee: true,
            console_port: None,
            journal_general: Vec::new(),
            menu_ouvert: None,
            dialogue: Dialogue::Aucun,
            champ_nom: String::new(),
            champ_port: String::new(),
            champ_texte: String::new(),
            dialogue_erreur: String::new(),
            focus_dialogue: false,
        };
        app.journal_general.push(horodater("Gestionnaire de serveur démarré"));
        if let Some(a) = avertissement {
            app.journal_general.push(horodater(&a));
        }
        // Si un port est devenu indisponible entre-temps, on le note dans le journal général au lieu de planter.
        // on rouvre les salons de la dernière fois
        for c in config.salons {
            let coeur = Coeur::nouveau(c.port, c.nom.clone());
            match lancer(&coeur) {
                Ok(()) => {
                    app.journal_general.push(horodater(&format!(
                        "Salon « {} » rouvert sur le port {}",
                        c.nom, c.port
                    )));
                    app.salons.push(coeur);
                }
                Err(e) => app
                    .journal_general
                    .push(horodater(&format!("Salon « {} » : {}", c.nom, e.replace('\n', " ")))),
            }
        }
        app.salons.sort_by_key(|s| s.port);
        if app.salons.is_empty() {
            app.journal_general
                .push(horodater("Aucun salon ouvert. Clique sur Ajouter pour en créer un."));
        }
        app
    }

    /// Prend une photo (Vue) de chaque salon pour l'image en cours.
    fn vues(&self) -> Vec<Vue> {
        self.salons
            .iter()
            .map(|s| Vue {
                port: s.port,
                nom: verrou(&s.nom).clone(),
                pseudos: s.pseudos(),
                taille: s.taille(),
            })
            .collect()
    }

    // Si la ligne choisie n'existe plus (client parti, salon fermé), on remonte d'un cran
    fn corriger_selection(&mut self, vues: &[Vue]) {
        let nouvelle = match &self.selection {
            Sel::Aucune => None,
            s => match vues.iter().find(|v| Some(v.port) == s.port()) {
                None => Some(Sel::Aucune),
                Some(v) => match s {
                    Sel::Utilisateur(p, u) if !v.pseudos.contains(u) => Some(Sel::Connectes(*p)),
                    _ => None,
                },
            },
        };
        if let Some(n) = nouvelle {
            self.selection = n;
        }
    }

    /// Le salon concerné par la sélection (None si rien n'est sélectionné).
    fn salon_choisi(&self) -> Option<Arc<Coeur>> {
        let p = self.selection.port()?;
        self.salons.iter().find(|s| s.port == p).cloned()
    }

    /// Enregistre salons.json ; en cas d'échec, l'erreur est écrite dans le journal général.
    fn sauver(&mut self) {
        if let Err(e) = sauver_config(&self.salons) {
            self.journal_general.push(horodater(&e));
        }
    }

    /// Premier port libre à partir de 5000 : c'est la valeur proposée dans « Ajouter un salon ».
    fn port_libre_suivant(&self) -> u16 {
        let mut p = PORT_DEFAUT;
        while self.salons.iter().any(|s| s.port == p) {
            p += 1;
        }
        p
    }

    /// Place tous les éléments de la fenêtre : à gauche l'arbre et la console, à droite l'IP et les boutons.
    /// Les boutons ne font rien eux-mêmes : ils écrivent l'`action` demandée.
    fn mise_en_page(&mut self, ui: &mut Ui, vues: &[Vue], action: &mut Action) {
        let zone = ui.max_rect();
        let larg_droite = 140.0;
        let ecart = 8.0;
        let gauche = Rect::from_min_max(zone.min, pos2(zone.max.x - larg_droite - ecart, zone.max.y));
        let droite = Rect::from_min_max(pos2(zone.max.x - larg_droite, zone.min.y), zone.max);

        let h_max = (gauche.height() - ecart - 60.0).max(60.0);
        let h_arbre = ((gauche.height() - ecart) * 0.58).clamp(60.0, h_max);
        let arbre = Rect::from_min_size(gauche.min, vec2(gauche.width(), h_arbre));
        let console = Rect::from_min_max(pos2(gauche.min.x, arbre.max.y + ecart), gauche.max);

        // ----- l'arbre des salons -----
        ui.allocate_new_ui(UiBuilder::new().id_salt("zone_arbre").max_rect(arbre), |ui| {
            liste_defilante98(ui, arbre, &mut self.defil_arbre, |ui| {
                dessiner_arbre(
                    ui,
                    vues,
                    &mut self.selection,
                    &mut self.repliees,
                    &mut self.users_ouverts,
                );
            });
        });

        // ----- la console du salon choisi -----
        let port_actuel = self.selection.port();
        if port_actuel != self.console_port {
            self.console_port = port_actuel;
            self.console_collee = true; // on repart du bas quand on change de salon
        }
        let lignes: Vec<String> = match port_actuel.and_then(|p| self.salons.iter().find(|s| s.port == p)) {
            Some(s) => verrou(&s.journal).clone(),
            None => self.journal_general.clone(),
        };
        ui.allocate_new_ui(UiBuilder::new().id_salt("zone_console").max_rect(console), |ui| {
            console98(
                ui,
                console,
                &mut self.defil_console,
                &mut self.console_collee,
                &lignes,
            );
        });

        // ----- colonne de droite -----
        let p = ui.painter().clone();
        let mut y = droite.min.y;

        // IP de la machine (lecture seule)
        p.text(
            pos2(droite.min.x, y + 13.0),
            Align2::LEFT_CENTER,
            "IP :",
            egui::TextStyle::Button.resolve(ui.style()),
            NOIR,
        );
        let champ_ip = net(Rect::from_min_max(
            pos2(droite.min.x + 30.0, y),
            pos2(droite.max.x, y + 26.0),
        ));
        p.rect_filled(champ_ip, 0.0, BLANC);
        creux98(&p, champ_ip);
        p.with_clip_rect(champ_ip.shrink(2.0)).text(
            pos2(champ_ip.left() + 5.0, champ_ip.center().y),
            Align2::LEFT_CENTER,
            &self.ip,
            egui::TextStyle::Button.resolve(ui.style()),
            NOIR,
        );
        y += 26.0 + 12.0;

        // Règle des boutons grisés : Supprimer, Renommer, Annonce et Nettoyer demandent un salon sélectionné ;
        // Expulser demande en plus un pseudo sélectionné.
        let a_salon = self.selection.port().is_some();
        let a_user = matches!(self.selection, Sel::Utilisateur(..));
        let h_groupe = 16.0 + 3.0 * 28.0 + 2.0 * 6.0 + 12.0;
        let larg_bouton = larg_droite - 28.0;
        let taille = Some(vec2(larg_bouton, 28.0));

        // groupe "Serveur"
        let g1 = Rect::from_min_size(pos2(droite.min.x, y), vec2(larg_droite, h_groupe));
        groupe98(&p, g1, "Serveur");
        ui.allocate_new_ui(
            UiBuilder::new()
                .id_salt("groupe_serveur")
                .max_rect(Rect::from_min_size(
                    pos2(g1.min.x + 14.0, g1.min.y + 18.0),
                    vec2(larg_bouton, h_groupe - 18.0),
                )),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                if bouton98(ui, "Ajouter", taille).clicked() {
                    *action = Action::Ajouter;
                }
                if bouton98_etat(ui, "Supprimer", taille, a_salon).clicked() {
                    *action = Action::Supprimer;
                }
                if bouton98_etat(ui, "Renommer", taille, a_salon).clicked() {
                    *action = Action::Renommer;
                }
            },
        );
        y += h_groupe + 12.0;

        // groupe "Administration"
        let g2 = Rect::from_min_size(pos2(droite.min.x, y), vec2(larg_droite, h_groupe));
        groupe98(&p, g2, "Administration");
        ui.allocate_new_ui(
            UiBuilder::new()
                .id_salt("groupe_admin")
                .max_rect(Rect::from_min_size(
                    pos2(g2.min.x + 14.0, g2.min.y + 18.0),
                    vec2(larg_bouton, h_groupe - 18.0),
                )),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                if bouton98_etat(ui, "Expulser", taille, a_user).clicked() {
                    *action = Action::Expulser;
                }
                if bouton98_etat(ui, "Annonce", taille, a_salon).clicked() {
                    *action = Action::Annonce;
                }
                if bouton98_etat(ui, "Nettoyer", taille, a_salon).clicked() {
                    *action = Action::Nettoyer;
                }
            },
        );
    }

    /// Dessine la barre de menus (Fichier / Recherche / Aide) et le menu déroulant « Fichier ».
    /// Seul « Fichier » a un contenu pour l'instant : Ouvrir le dossier des discussions, Quitter.
    fn barre_menus(&mut self, ctx: &egui::Context, action: &mut Action) {
        let noms = ["Fichier", "Recherche", "Aide"];
        let mut rects = [Rect::NOTHING; 3];
        let mut clic: Option<usize> = None;
        egui::TopBottomPanel::top("menus")
            .frame(egui::Frame::none().fill(GRIS).inner_margin(egui::Margin::symmetric(2.0, 2.0)))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    for (i, nom) in noms.iter().enumerate() {
                        let r = menu98(ui, nom, self.menu_ouvert == Some(i));
                        rects[i] = r.rect;
                        if r.clicked() {
                            clic = Some(i);
                        }
                    }
                });
                ui.add_space(2.0);
                let y = ui.cursor().top();
                let (x0, x1) = (ui.max_rect().left() - 2.0, ui.max_rect().right() + 2.0);
                trait_h(ui.painter(), x0, x1, y, FONCE);
                trait_h(ui.painter(), x0, x1, y + 1.0, BLANC);
                ui.add_space(2.0);
            });

        if let Some(i) = clic {
            // seul "Fichier" a un menu déroulant pour l'instant
            self.menu_ouvert = if i == 0 && self.menu_ouvert != Some(0) { Some(0) } else { None };
        }
        // On ne dessine le menu déroulant que s'il est ouvert.
        if self.menu_ouvert != Some(0) {
            return;
        }
        let ancre = rects[0];
        let mut choix_fait = false;
        let zone = egui::Area::new(egui::Id::new("menu_fichier"))
            .order(egui::Order::Foreground)
            .fixed_pos(ancre.left_bottom())
            .show(ctx, |ui| {
                let cadre = egui::Frame::none()
                    .fill(GRIS)
                    .inner_margin(egui::Margin::same(3.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        if entree98(ui, "Ouvrir le dossier des discussions", Marque::Aucune, true).clicked() {
                            *action = Action::OuvrirDossier;
                            choix_fait = true;
                        }
                        separateur98(ui);
                        if entree98(ui, "Quitter", Marque::Aucune, true).clicked() {
                            *action = Action::Quitter;
                            choix_fait = true;
                        }
                    });
                biseau(ui.painter(), net(cadre.response.rect), BLANC, NOIR, CLAIR, FONCE);
            })
            .response
            .rect;
        if choix_fait {
            self.menu_ouvert = None;
        // Un clic en dehors du menu le referme (comme dans Windows).
        } else if ctx.input(|i| i.pointer.primary_pressed()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if !zone.contains(pos) && !ancre.contains(pos) {
                    self.menu_ouvert = None;
                }
            }
        }
    }

    /// Exécute l'action demandée. Pour Ajouter / Renommer / Annonce, on prépare les champs de saisie
    /// et on ouvre le dialogue correspondant ; pour Supprimer / Nettoyer, on ouvre une confirmation.
    fn executer(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Aucune => {}
            Action::Ajouter => {
                self.champ_nom.clear();
                self.champ_port = self.port_libre_suivant().to_string();
                self.dialogue_erreur.clear();
                self.focus_dialogue = true;
                self.dialogue = Dialogue::Ajout;
            }
            Action::Supprimer => {
                if self.salon_choisi().is_some() {
                    self.dialogue = Dialogue::Supprimer;
                }
            }
            Action::Renommer => {
                if let Some(s) = self.salon_choisi() {
                    self.champ_nom = verrou(&s.nom).clone();
                    self.dialogue_erreur.clear();
                    self.focus_dialogue = true;
                    self.dialogue = Dialogue::Renommer;
                }
            }
            Action::Expulser => {
                if let (Some(s), Sel::Utilisateur(p, u)) = (self.salon_choisi(), self.selection.clone()) {
                    s.expulser(&u);
                    self.selection = Sel::Connectes(p);
                }
            }
            Action::Annonce => {
                if self.salon_choisi().is_some() {
                    self.champ_texte.clear();
                    self.dialogue_erreur.clear();
                    self.focus_dialogue = true;
                    self.dialogue = Dialogue::Annonce;
                }
            }
            Action::Nettoyer => {
                if self.salon_choisi().is_some() {
                    self.dialogue = Dialogue::Nettoyer;
                }
            }
            Action::OuvrirDossier => {
                let _ = fs::create_dir_all(DOSSIER);
                // Ouvre le dossier dans l'explorateur : « explorer » sous Windows, « xdg-open » sous Linux.
                let programme = if cfg!(windows) { "explorer" } else { "xdg-open" };
                let _ = std::process::Command::new(programme).arg(DOSSIER).spawn();
            }
            Action::Quitter => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    /// Vérifie le formulaire « Ajouter un salon » : port entier, entre 1024 et 65535 (les petits ports sont réservés
    /// au système), pas déjà pris par un autre salon. Nom vide = nom par défaut.
    /// Si tout va bien, on ouvre le port ; sinon l'erreur s'affiche en rouge dans le dialogue.
    fn valider_ajout(&mut self) {
        let port: u16 = match self.champ_port.trim().parse() {
            Ok(p) => p,
            Err(_) => {
                self.dialogue_erreur = format!(
                    "Port invalide : '{}' (entier entre 1024 et 65535 attendu)",
                    self.champ_port.trim()
                );
                return;
            }
        };
        if port < 1024 {
            self.dialogue_erreur = "Choisis un port entre 1024 et 65535 (les petits ports sont réservés).".to_string();
            return;
        }
        if self.salons.iter().any(|s| s.port == port) {
            self.dialogue_erreur = format!("Le port {} est déjà utilisé par un autre salon.", port);
            return;
        }
        let nom = if self.champ_nom.trim().is_empty() {
            NOM_DEFAUT.to_string()
        } else {
            self.champ_nom.trim().to_string()
        };
        let coeur = Coeur::nouveau(port, nom);
        match lancer(&coeur) {
            Ok(()) => {
                self.salons.push(coeur);
                self.salons.sort_by_key(|s| s.port);
                self.selection = Sel::Salon(port);
                self.sauver();
                self.dialogue = Dialogue::Aucun;
            }
            Err(e) => self.dialogue_erreur = e,
        }
    }

    /// Affiche la boîte de dialogue ouverte (s'il y en a une) et traite sa réponse.
    /// Touches : Entrée valide, Échap annule. Même schéma pour chaque dialogue :
    ///   1. on dessine la fenêtre et on note si on a cliqué sur OK / Annuler / la croix
    ///   2. une fois la fenêtre dessinée, on applique le résultat (c'est ce qui évite de modifier l'état pendant le dessin)
    fn afficher_dialogue(&mut self, ctx: &egui::Context) {
        let echap = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let entree = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let nom_salon = self
            .salon_choisi()
            .map(|s| verrou(&s.nom).clone())
            .unwrap_or_default();

        match self.dialogue {
            Dialogue::Aucun => {}

            Dialogue::Ajout => {
                let mut valider = false;
                let mut annuler = false;
                let croix = fenetre98(ctx, "dlg_ajout", "Ajouter un salon", 330.0, Align2::CENTER_CENTER, vec2(0.0, 0.0), |ui| {
                    egui::Frame::none().inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
                        ui.set_width(306.0);
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        egui::Grid::new("grille_ajout").num_columns(2).spacing([10.0, 10.0]).show(ui, |ui| {
                            ui.label("Nom du salon :");
                            let r = champ98(ui, &mut self.champ_nom, 160.0, NOM_DEFAUT);
                            // Au 1er affichage, le champ prend le focus : on peut taper tout de suite sans cliquer.
                            if self.focus_dialogue {
                                r.request_focus();
                                self.focus_dialogue = false;
                            }
                            ui.end_row();
                            ui.label("Port :");
                            let r = champ98(ui, &mut self.champ_port, 160.0, "");
                            // Appuyer sur Entrée dans un champ lui fait perdre le focus : on le détecte pour valider.
                            if r.lost_focus() && entree {
                                valider = true;
                            }
                            ui.end_row();
                        });
                        if !self.dialogue_erreur.is_empty() {
                            ui.colored_label(ROUGE, &self.dialogue_erreur);
                        }
                        ui.horizontal(|ui| {
                            if bouton98(ui, "Ajouter", Some(vec2(110.0, 28.0))).clicked() {
                                valider = true;
                            }
                            if bouton98(ui, "Annuler", Some(vec2(110.0, 28.0))).clicked() {
                                annuler = true;
                            }
                        });
                    });
                });
                if croix || annuler || echap {
                    self.dialogue = Dialogue::Aucun;
                } else if valider {
                    self.valider_ajout();
                }
            }

            Dialogue::Renommer => {
                let mut valider = false;
                let mut annuler = false;
                let croix = fenetre98(ctx, "dlg_renommer", "Renommer le salon", 320.0, Align2::CENTER_CENTER, vec2(0.0, 0.0), |ui| {
                    egui::Frame::none().inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
                        ui.set_width(296.0);
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        ui.label("Nouveau nom :");
                        let r = champ98(ui, &mut self.champ_nom, 270.0, "");
                        if self.focus_dialogue {
                            r.request_focus();
                            self.focus_dialogue = false;
                        }
                        if r.lost_focus() && entree {
                            valider = true;
                        }
                        ui.horizontal(|ui| {
                            if bouton98(ui, "Valider", Some(vec2(110.0, 28.0))).clicked() {
                                valider = true;
                            }
                            if bouton98(ui, "Annuler", Some(vec2(110.0, 28.0))).clicked() {
                                annuler = true;
                            }
                        });
                    });
                });
                if croix || annuler || echap {
                    self.dialogue = Dialogue::Aucun;
                } else if valider {
                    let nouveau = self.champ_nom.trim().to_string();
                    if let Some(s) = self.salon_choisi() {
                        if !nouveau.is_empty() {
                            s.renommer(&nouveau);
                            self.sauver();
                        }
                    }
                    self.dialogue = Dialogue::Aucun;
                }
            }

            Dialogue::Annonce => {
                let mut envoyer = false;
                let mut annuler = false;
                let titre = format!("Annonce dans « {} »", nom_salon);
                let croix = fenetre98(ctx, "dlg_annonce", &titre, 360.0, Align2::CENTER_CENTER, vec2(0.0, 0.0), |ui| {
                    egui::Frame::none().inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
                        ui.set_width(336.0);
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        ui.label("Message envoyé à tous les connectés, en rouge, signé Administrateur :");
                        let r = champ98(ui, &mut self.champ_texte, 310.0, "");
                        if self.focus_dialogue {
                            r.request_focus();
                            self.focus_dialogue = false;
                        }
                        if r.lost_focus() && entree {
                            envoyer = true;
                        }
                        if !self.dialogue_erreur.is_empty() {
                            ui.colored_label(ROUGE, &self.dialogue_erreur);
                        }
                        ui.horizontal(|ui| {
                            if bouton98(ui, "Envoyer", Some(vec2(110.0, 28.0))).clicked() {
                                envoyer = true;
                            }
                            if bouton98(ui, "Annuler", Some(vec2(110.0, 28.0))).clicked() {
                                annuler = true;
                            }
                        });
                    });
                });
                if croix || annuler || echap {
                    self.dialogue = Dialogue::Aucun;
                } else if envoyer {
                    let texte = self.champ_texte.trim().to_string();
                    if texte.is_empty() {
                        self.dialogue_erreur = "Écris un message avant d'envoyer.".to_string();
                    } else if let Some(s) = self.salon_choisi() {
                        s.annoncer(&texte);
                        self.dialogue = Dialogue::Aucun;
                    }
                }
            }

            // Suppression : le salon est fermé et retiré, mais son fichier de discussion est CONSERVÉ sur le disque.
            Dialogue::Supprimer => {
                let nb = self.salon_choisi().map(|s| s.pseudos().len()).unwrap_or(0);
                let question = format!(
                    "Fermer le salon « {} » ?\n{} connecté(s) seront déconnectés. Le fichier de discussion est conservé.",
                    nom_salon, nb
                );
                if let Some(oui) = confirmer98(ctx, "dlg_suppr", "Supprimer le salon", &question, "Supprimer", "Annuler") {
                    if oui {
                        if let Some(s) = self.salon_choisi() {
                            s.fermer();
                            self.journal_general.push(horodater(&format!(
                                "Salon « {} » (port {}) supprimé",
                                nom_salon, s.port
                            )));
                            self.salons.retain(|x| x.port != s.port);
                            self.selection = Sel::Aucune;
                            self.sauver();
                        }
                    }
                    self.dialogue = Dialogue::Aucun;
                }
            }

            // Nettoyage : vide le fichier de discussion. Irréversible, d'où la confirmation.
            Dialogue::Nettoyer => {
                let taille = self.salon_choisi().map(|s| s.taille()).unwrap_or(0);
                let question = format!(
                    "Effacer l'historique de « {} » ?\nLe fichier de discussion ({}) sera vidé. Impossible de l'annuler.",
                    nom_salon,
                    format_taille(taille)
                );
                if let Some(oui) = confirmer98(ctx, "dlg_nettoyer", "Nettoyer", &question, "Effacer", "Annuler") {
                    if oui {
                        if let Some(s) = self.salon_choisi() {
                            s.nettoyer();
                        }
                    }
                    self.dialogue = Dialogue::Aucun;
                }
            }
        }
    }
}

/// Petite fenêtre « Oui / Non » : Some(true) = oui, Some(false) = non ou fermée, None = pas encore de réponse.
fn confirmer98(ctx: &egui::Context, id: &str, titre: &str, question: &str, oui: &str, non: &str) -> Option<bool> {
    let mut reponse = None;
    let croix = fenetre98(ctx, id, titre, 360.0, Align2::CENTER_CENTER, vec2(0.0, 0.0), |ui| {
        egui::Frame::none().inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
            ui.set_width(336.0);
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            ui.label(question);
            ui.horizontal(|ui| {
                if bouton98(ui, oui, Some(vec2(110.0, 28.0))).clicked() {
                    reponse = Some(true);
                }
                if bouton98(ui, non, Some(vec2(110.0, 28.0))).clicked() {
                    reponse = Some(false);
                }
            });
        });
    });
    if croix || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        Some(false)
    } else {
        reponse
    }
}

/// Cadre « groupe » gravé (trait gris foncé + trait blanc décalé d'un pixel) avec un titre posé sur le bord haut.
fn groupe98(p: &Painter, r: Rect, titre: &str) {
    let r = net(r);
    let (l, t, rt, b) = (r.left(), r.top() + 8.0, r.right(), r.bottom());
    // blanc, décalé d'un pixel vers le bas-droite
    trait_h(p, l + 1.0, rt, t + 1.0, BLANC);
    trait_h(p, l + 1.0, rt, b - 1.0, BLANC);
    trait_v(p, l + 1.0, t + 1.0, b, BLANC);
    trait_v(p, rt - 1.0, t + 1.0, b, BLANC);
    // gris foncé
    trait_h(p, l, rt - 1.0, t, FONCE);
    trait_h(p, l, rt - 1.0, b - 2.0, FONCE);
    trait_v(p, l, t, b - 1.0, FONCE);
    trait_v(p, rt - 2.0, t, b - 1.0, FONCE);
    // le titre efface le trait du haut derrière lui
    let police = egui::FontId::proportional(13.0);
    let g = p.layout_no_wrap(titre.to_string(), police.clone(), NOIR);
    let fond = Rect::from_min_size(pos2(l + 8.0, t - 8.0), vec2(g.size().x + 6.0, 16.0));
    p.rect_filled(fond, 0.0, GRIS);
    p.text(pos2(l + 11.0, t), Align2::LEFT_CENTER, titre, police, NOIR);
}

/// La console : zone blanche en creux, texte à chasse fixe, barre de défilement à droite.
/// La barre native d'egui est cachée (AlwaysHidden) : on gère nous-mêmes la position (`offset`)
/// et on dessine notre propre barre Windows 98 (barre98).
/// `collee` = la console suit les nouvelles lignes ; si on remonte avec la barre, elle arrête de suivre,
/// et dès qu'on redescend tout en bas elle suit de nouveau.
fn console98(ui: &mut Ui, zone: Rect, offset: &mut f32, collee: &mut bool, lignes: &[String]) {
    let zone = net(zone);
    ui.painter().rect_filled(zone, 0.0, BLANC);
    creux98(ui.painter(), zone);
    let interieur = zone.shrink(2.0);
    let vue = Rect::from_min_max(interieur.min, pos2(interieur.max.x - LB, interieur.max.y));
    let rect_v = Rect::from_min_max(pos2(interieur.max.x - LB, interieur.min.y), interieur.max);

    let defil = *offset;
    let sortie = ui
        .allocate_new_ui(UiBuilder::new().id_salt("console_texte").max_rect(vue.shrink(3.0)), |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .drag_to_scroll(false)
                .scroll_offset(vec2(0.0, defil))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
                    for l in lignes {
                        let couleur = if l.contains("ADMINISTRATEUR") { ROUGE } else { NOIR };
                        ui.add(
                            egui::Label::new(egui::RichText::new(l).monospace().size(12.5).color(couleur))
                                .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                    }
                })
        })
        .inner;

    // On mesure le texte pour savoir jusqu'où on peut défiler (max_off).
    let contenu_h = sortie.content_size.y;
    let vue_h = sortie.inner_rect.height();
    let max_off = (contenu_h - vue_h).max(0.0);
    let mut off = sortie.state.offset.y;
    // si l'utilisateur a remonté, on arrête de suivre les nouvelles lignes
    if off < *offset - 0.5 {
        *collee = false;
    }
    if *collee {
        off = max_off;
    }
    barre98(ui, "barre_console", rect_v, true, &mut off, max_off, contenu_h, vue_h);
    *collee = off >= max_off - 0.5;
    if (off - sortie.state.offset.y).abs() > 0.5 {
        ui.ctx().request_repaint();
    }
    *offset = off;
}

/// Petite case « + » / « − » de l'arbre (9x9 pixels). `replie = true` : on dessine le « + » (branche fermée).
fn boite98(p: &Painter, boite: Rect, replie: bool) {
    p.rect_filled(boite, 0.0, BLANC);
    trait_h(p, boite.left(), boite.right(), boite.top(), FONCE);
    trait_h(p, boite.left(), boite.right(), boite.bottom() - 1.0, FONCE);
    trait_v(p, boite.left(), boite.top(), boite.bottom(), FONCE);
    trait_v(p, boite.right() - 1.0, boite.top(), boite.bottom(), FONCE);
    trait_h(p, boite.left() + 2.0, boite.left() + 7.0, boite.top() + 4.0, NOIR);
    if replie {
        trait_v(p, boite.left() + 4.0, boite.top() + 2.0, boite.top() + 7.0, NOIR);
    }
}

/// Texte d'une ligne de l'arbre. La ligne sélectionnée est en blanc sur bleu marine.
fn texte_ligne(p: &Painter, police: &egui::FontId, x: f32, cy: f32, texte: &str, choisie: bool) {
    let couleur = if choisie { BLANC } else { NOIR };
    let g = p.layout_no_wrap(texte.to_string(), police.clone(), couleur);
    if choisie {
        p.rect_filled(
            Rect::from_min_size(pos2(x - 3.0, cy - 9.0), vec2(g.size().x + 6.0, 18.0)),
            0.0,
            BLEU,
        );
    }
    p.galley(pos2(x, (cy - g.size().y / 2.0).round()), g, couleur);
}

/// Ajoute le port à l'ensemble s'il n'y est pas, l'enlève sinon (sert à déplier / replier).
fn basculer(ensemble: &mut HashSet<u16>, port: u16) {
    if !ensemble.remove(&port) {
        ensemble.insert(port);
    }
}

/// Dessine l'arbre des salons, avec ses pointillés :
///     5000 (Salle 1)
///       ├ Connecté : 2      (clic : déplie la liste des pseudos)
///       │   ├ pseudo1
///       │   └ pseudo2
///       └ Taille : 357 o
/// `repliees` = salons repliés ; `ouverts` = salons dont la liste des connectés est dépliée.
/// Un clic sur une ligne la sélectionne (`sel`) ; un double-clic ou un clic sur la case +/- plie / déplie.
fn dessiner_arbre(
    ui: &mut Ui,
    vues: &[Vue],
    sel: &mut Sel,
    repliees: &mut HashSet<u16>,
    ouverts: &mut HashSet<u16>,
) {
    let police = egui::TextStyle::Button.resolve(ui.style());
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    if vues.is_empty() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Aucun salon ouvert.").color(FONCE));
        });
        return;
    }

    for v in vues {
        // ===== ligne du salon : "5000 (Salle 1)" =====
        let replie = repliees.contains(&v.port);
        let (rect, rep) = ui.allocate_exact_size(vec2(ui.available_width(), H_LIGNE), Sense::click());
        let rect = net(rect);
        let x0 = rect.left();
        let cy = rect.center().y.round();
        let boite = Rect::from_min_size(pos2(x0 + 4.0, cy - 4.0), vec2(9.0, 9.0));
        let rb = ui.interact(boite, egui::Id::new(("boite_salon", v.port)), Sense::click());
        if rep.clicked() {
            *sel = Sel::Salon(v.port);
        }
        if rep.double_clicked() || rb.clicked() {
            basculer(repliees, v.port);
        }
        let replie_maintenant = repliees.contains(&v.port);
        {
            let p = ui.painter();
            boite98(p, boite, replie_maintenant);
            if !replie_maintenant {
                pointille_v(p, x0 + 8.0, boite.bottom(), rect.bottom(), FONCE);
            }
            texte_ligne(p, &police, x0 + 20.0, cy, &format!("{} ({})", v.port, v.nom), *sel == Sel::Salon(v.port));
        }
        let _ = replie;
        if replie_maintenant {
            continue;
        }

        let x1 = x0 + 8.0; // trait vertical du niveau 1

        // ===== ligne "Connecté : N" =====
        let nb = v.pseudos.len();
        let ouvert = ouverts.contains(&v.port) && nb > 0;
        let (rect, rep) = ui.allocate_exact_size(vec2(ui.available_width(), H_LIGNE), Sense::click());
        let rect = net(rect);
        let cy = rect.center().y.round();
        let boite_u = Rect::from_min_size(pos2(x1 + 12.0, cy - 4.0), vec2(9.0, 9.0));
        let rbu = if nb > 0 {
            Some(ui.interact(boite_u, egui::Id::new(("boite_users", v.port)), Sense::click()))
        } else {
            None
        };
        if rep.clicked() {
            *sel = Sel::Connectes(v.port);
            if nb > 0 {
                basculer(ouverts, v.port); // un clic sur le nombre déplie / replie la liste
            }
        }
        if let Some(r) = &rbu {
            if r.clicked() {
                basculer(ouverts, v.port);
            }
        }
        // (Ligne de calcul intermédiaire sans effet : `ouvert` est recalculé juste en dessous avec l'état à jour, après le clic.)
        let ouvert = ouvert ^ (ouverts.contains(&v.port) && nb > 0) ^ ouvert; // (relu ci-dessous)
        let _ = ouvert;
        let ouvert = ouverts.contains(&v.port) && nb > 0;
        {
            let p = ui.painter();
            pointille_v(p, x1, rect.top(), rect.bottom(), FONCE);
            if nb > 0 {
                pointille_h(p, x1, x1 + 12.0, cy, FONCE);
                boite98(p, boite_u, !ouvert);
                if ouvert {
                    pointille_v(p, x1 + 16.0, boite_u.bottom(), rect.bottom(), FONCE);
                }
            } else {
                pointille_h(p, x1, x1 + 22.0, cy, FONCE);
            }
            texte_ligne(p, &police, x1 + 26.0, cy, &format!("Connecté : {}", nb), *sel == Sel::Connectes(v.port));
        }

        // ===== la liste des connectés (si dépliée) =====
        if ouvert {
            let x2 = x1 + 16.0;
            for (k, pseudo) in v.pseudos.iter().enumerate() {
                let (rect, rep) = ui.allocate_exact_size(vec2(ui.available_width(), H_LIGNE), Sense::click());
                let rect = net(rect);
                let cy = rect.center().y.round();
                if rep.clicked() {
                    *sel = Sel::Utilisateur(v.port, pseudo.clone());
                }
                let dernier = k + 1 == v.pseudos.len();
                let p = ui.painter();
                pointille_v(p, x1, rect.top(), rect.bottom(), FONCE); // le trait du niveau 1 continue
                pointille_v(p, x2, rect.top(), if dernier { cy } else { rect.bottom() }, FONCE);
                pointille_h(p, x2, x2 + 12.0, cy, FONCE);
                let choisie = *sel == Sel::Utilisateur(v.port, pseudo.clone());
                texte_ligne(p, &police, x2 + 16.0, cy, pseudo, choisie);
            }
        }

        // ===== ligne "Taille : 357 o" =====
        let (rect, rep) = ui.allocate_exact_size(vec2(ui.available_width(), H_LIGNE), Sense::click());
        let rect = net(rect);
        let cy = rect.center().y.round();
        if rep.clicked() {
            *sel = Sel::Taille(v.port);
        }
        let p = ui.painter();
        pointille_v(p, x1, rect.top(), cy, FONCE);
        pointille_h(p, x1, x1 + 22.0, cy, FONCE);
        texte_ligne(p, &police, x1 + 26.0, cy, &format!("Taille : {}", format_taille(v.taille)), *sel == Sel::Taille(v.port));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // les connexions arrivent dans d'autres threads : on se redessine régulièrement
        // Les connexions arrivent dans d'autres threads, que egui ne voit pas : on redessine au moins toutes les 400 ms.
        ctx.request_repaint_after(Duration::from_millis(400));

        let vues = self.vues();
        self.corriger_selection(&vues);
        let mut action = Action::Aucune;

        // 1. Barre de titre en dégradé (grise quand la fenêtre n'est pas active)
        let active = ctx.input(|i| i.focused);
        egui::TopBottomPanel::top("titre")
            .frame(egui::Frame::none())
            .show_separator_line(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                let (g, d, texte) = if active {
                    (TITRE_ACTIF_G, TITRE_ACTIF_D, BLANC)
                } else {
                    (TITRE_INACTIF_G, TITRE_INACTIF_D, GRIS)
                };
                degrade_h(ui.painter(), rect, g, d);
                let police = egui::FontId::proportional(14.0);
                let pos = pos2(rect.left() + 6.0, rect.center().y);
                let titre = "Gestionnaire du serveur";
                ui.painter().text(pos, Align2::LEFT_CENTER, titre, police.clone(), texte);
                ui.painter().text(pos + vec2(1.0, 0.0), Align2::LEFT_CENTER, titre, police, texte);
            });

        // 2. Barre de menus
        self.barre_menus(ctx, &mut action);

        // 3. Contenu
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(GRIS).inner_margin(egui::Margin::same(8.0)))
            .show(ctx, |ui| {
                self.mise_en_page(ui, &vues, &mut action);
            });

        // 4. Actions et fenêtres de dialogue
        self.executer(ctx, action);
        self.afficher_dialogue(ctx);
    }
}

/// Point d'entrée : crée la fenêtre (540x520, taille minimale 460x440), applique le thème Windows 98
/// puis lance l'application.
fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([540.0, 520.0])
            .with_min_inner_size([460.0, 440.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Gestionnaire du serveur",
        options,
        Box::new(|cc| {
            style_win98(&cc.egui_ctx);
            Ok(Box::new(App::nouveau()))
        }),
    )
}