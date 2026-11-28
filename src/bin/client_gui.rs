// client_gui.rs : le CLIENT graphique de la messagerie (style Windows 98).
//
// À quoi ça sert ? Se connecter à un salon créé avec le gestionnaire de serveur (serveur_gui.rs),
// écrire et lire des messages, et garder une liste de serveurs favoris.
//
// Les deux écrans :
//   - écran de connexion : IP + port + pseudo (ecran_connexion)
//   - écran de chat       : messages, saisie, compteur de connectés (ecran_chat)
//
// Comment ça marche (à lire dans cet ordre) :
//   1. Au clic sur « Se connecter », `ouvrir_connexion` ouvre une connexion TCP et envoie le pseudo.
//   2. Le serveur répond « #SALON nom » (accepté) ou « #REFUS raison » (refusé).
//   3. Si c'est accepté, un THREAD (petit programme parallèle) écoute le serveur en permanence.
//      Il envoie ce qu'il reçoit à la fenêtre par un « canal » (channel) : le thread écrit d'un côté,
//      la fenêtre lit de l'autre. Ainsi la fenêtre ne se fige jamais en attendant un message.
//   4. À chaque image, `update` vide le canal : chaque ligne devient un Evenement.
//
// Les lignes du protocole (une ligne = un message) :
//   #SALON nom   nom du salon          #USERS n   nombre de connectés
//   #ADMIN texte annonce (en rouge)    #EXPULSE   on a été expulsé
//   #REFUS ...   connexion refusée     autre texte = un message normal
//
// Fichier créé à côté du programme : serveurs.json (les serveurs enregistrés : machine > salles).

// En version « release » (cargo build --release), pas de fenêtre noire (console) derrière le programme.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use egui::{pos2, vec2, Align2, Color32, Painter, Pos2, Rect, Response, Sense, Ui, Vec2};

#[path = "../win98.rs"]
mod win98;
use win98::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::Duration;

/// Un message affiché dans la zone de discussion, avec l'heure à laquelle il a été envoyé ou reçu.
struct Message {
    heure: DateTime<Local>,
    texte: String,
    admin: bool, // annonce de l'administrateur : affichée en gros et en rouge
}

impl Message {
    /// Message normal : l'heure est celle de MAINTENANT sur cet ordinateur.
    fn nouveau(texte: String) -> Self {
        Message {
            heure: Local::now(),
            texte,
            admin: false,
        }
    }

    /// Annonce de l'administrateur : le texte est préfixé « ADMINISTRATEUR : » et `admin = true` (affichage rouge et gros).
    fn admin(texte: String) -> Self {
        Message {
            heure: Local::now(),
            texte: format!("ADMINISTRATEUR : {}", texte),
            admin: true,
        }
    }
}

// ===== Serveurs enregistrés (fichier JSON) =====
/// Fichier où l'on retient les serveurs favoris (créé à côté du programme).
const FICHIER_SERVEURS: &str = "serveurs.json";

#[derive(Serialize, Deserialize, Clone, Default)]
/// Un salon enregistré : son port et son nom.
struct Salle {
    port: u16,
    nom: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
/// Une machine enregistrée : son IP, un nom facultatif (« PC du salon »...) et ses salles.
/// `#[serde(default)]` : si un champ manque dans le fichier, on met une valeur vide au lieu de planter.
struct Machine {
    ip: String,
    #[serde(default)]
    nom: String,
    #[serde(default)]
    salles: Vec<Salle>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
/// Tout le contenu de serveurs.json : la liste des machines (chacune avec ses salles).
struct Donnees {
    #[serde(default)]
    machines: Vec<Machine>,
}

/// Lit serveurs.json au démarrage. Renvoie les données + un message d'avertissement (vide si tout va bien).
///   - fichier absent  : normal au 1er lancement, liste vide
///   - fichier abîmé   : on le met de côté (serveurs.json.abime) pour ne rien perdre, et on repart d'une liste vide
fn charger_donnees() -> (Donnees, String) {
    match std::fs::read_to_string(FICHIER_SERVEURS) {
        Ok(texte) => match serde_json::from_str::<Donnees>(&texte) {
            Ok(d) => (d, String::new()),
            Err(e) => {
                let _ = std::fs::rename(FICHIER_SERVEURS, "serveurs.json.abime");
                (
                    Donnees::default(),
                    format!(
                        "{} illisible ({}). Copie gardée dans serveurs.json.abime, liste vide.",
                        FICHIER_SERVEURS, e
                    ),
                )
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Donnees::default(), String::new()),
        Err(e) => (
            Donnees::default(),
            format!("Lecture de {} impossible : {}", FICHIER_SERVEURS, e),
        ),
    }
}

/// Écrit les données dans serveurs.json (mise en forme lisible).
fn sauvegarder_donnees(d: &Donnees) -> Result<(), String> {
    let texte = serde_json::to_string_pretty(d).map_err(|e| e.to_string())?;
    std::fs::write(FICHIER_SERVEURS, texte)
        .map_err(|e| format!("Enregistrement de {} impossible : {}", FICHIER_SERVEURS, e))
}

#[derive(Clone, Copy, PartialEq)]
/// Ligne choisie dans la liste des serveurs : aucune, une machine (n° i), ou une salle (machine i, salle j).
enum Selection {
    Aucune,
    Machine(usize),
    Salle(usize, usize),
}

#[derive(Clone, Copy, PartialEq)]
/// Quelle fenêtre des serveurs enregistrés est ouverte : aucune, la liste, le formulaire d'ajout, ou « Renommer ».
enum EcranServeurs {
    Aucun,
    Liste,
    Ajout,
    Renommer,
}

/// Dessine l'arbre des serveurs enregistrés :
///     192.168.1.23 (PC du salon)
///       ├ 5000 (Salle 1)
///       └ 5001 (Salle 2)
/// Un clic sélectionne, un double-clic (ou la case +/-) plie / déplie une machine.
/// Renvoie la salle sur laquelle on a double-cliqué, pour s'y connecter.
/// `repliees` = les IP des machines repliées.
fn dessiner_arbre(
    ui: &mut Ui,
    donnees: &Donnees,
    selection: &mut Selection,
    repliees: &mut HashSet<String>,
) -> Option<(usize, usize)> {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let mut charger = None;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    if donnees.machines.is_empty() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Aucun serveur enregistré.").color(FONCE));
        });
        return None;
    }

    for (i, m) in donnees.machines.iter().enumerate() {
        let replie = repliees.contains(&m.ip);
        let a_salles = !m.salles.is_empty();

        // ----- ligne de la machine -----
        let (rect, rep) = ui.allocate_exact_size(vec2(ui.available_width(), H_LIGNE), Sense::click());
        let rect = net(rect);
        let x0 = rect.left();
        let cy = rect.center().y.round();
        let boite = Rect::from_min_size(pos2(x0 + 4.0, cy - 4.0), vec2(9.0, 9.0));
        let rb = if a_salles {
            Some(ui.interact(boite, egui::Id::new(("boite", i)), Sense::click()))
        } else {
            None
        };
        let mut bascule = false;
        if rep.clicked() {
            *selection = Selection::Machine(i);
        }
        if rep.double_clicked() && a_salles {
            bascule = true;
        }
        if let Some(rb) = &rb {
            if rb.clicked() {
                bascule = true;
            }
        }
        if bascule {
            if replie {
                repliees.remove(&m.ip);
            } else {
                repliees.insert(m.ip.clone());
            }
        }

        let choisie = *selection == Selection::Machine(i);
        let couleur = if choisie { BLANC } else { NOIR };
        let p = ui.painter();
        if a_salles {
            p.rect_filled(boite, 0.0, BLANC);
            trait_h(p, boite.left(), boite.right(), boite.top(), FONCE);
            trait_h(p, boite.left(), boite.right(), boite.bottom() - 1.0, FONCE);
            trait_v(p, boite.left(), boite.top(), boite.bottom(), FONCE);
            trait_v(p, boite.right() - 1.0, boite.top(), boite.bottom(), FONCE);
            trait_h(p, boite.left() + 2.0, boite.left() + 7.0, boite.top() + 4.0, NOIR);
            if replie {
                trait_v(p, boite.left() + 4.0, boite.top() + 2.0, boite.top() + 7.0, NOIR);
            } else {
                // ligne pointillée qui descend vers les salles
                pointille_v(p, boite.left() + 4.0, boite.bottom(), rect.bottom(), FONCE);
            }
        }
        dessiner_icone(p, pos2(x0 + 18.0, cy - 8.0), &ICONE_PC);

        let ip_g = p.layout_no_wrap(m.ip.clone(), police.clone(), couleur);
        let nom_g = p.layout_no_wrap(format!("({})", m.nom), police.clone(), couleur);
        let xt = x0 + 38.0;
        let largeur = ip_g.size().x + 2.0 + nom_g.size().x + 1.0;
        if choisie {
            p.rect_filled(
                Rect::from_min_size(pos2(xt - 3.0, cy - 9.0), vec2(largeur + 6.0, 18.0)),
                0.0,
                BLEU,
            );
        }
        let y = (cy - ip_g.size().y / 2.0).round();
        p.galley(pos2(xt, y), ip_g.clone(), couleur);
        let xn = xt + ip_g.size().x + 2.0;
        // le nom est écrit deux fois, décalé d'un pixel : faux gras
        p.galley(pos2(xn, y), nom_g.clone(), couleur);
        p.galley(pos2(xn + 1.0, y), nom_g, couleur);

        // ----- lignes des salles -----
        if a_salles && !replie {
            let nb = m.salles.len();
            for (j, salle) in m.salles.iter().enumerate() {
                let (rect, rep) =
                    ui.allocate_exact_size(vec2(ui.available_width(), H_LIGNE), Sense::click());
                let rect = net(rect);
                let cy = rect.center().y.round();
                if rep.clicked() {
                    *selection = Selection::Salle(i, j);
                }
                if rep.double_clicked() {
                    charger = Some((i, j));
                }
                let choisie = *selection == Selection::Salle(i, j);
                let couleur = if choisie { BLANC } else { NOIR };
                let p = ui.painter();

                let xv = x0 + 8.0;
                let bas = if j + 1 == nb { cy } else { rect.bottom() };
                pointille_v(p, xv, rect.top(), bas, FONCE);
                pointille_h(p, xv, x0 + 30.0, cy, FONCE);

                let g = p.layout_no_wrap(
                    format!("{} ({})", salle.port, salle.nom),
                    police.clone(),
                    couleur,
                );
                let xt = x0 + 34.0;
                if choisie {
                    p.rect_filled(
                        Rect::from_min_size(pos2(xt - 3.0, cy - 9.0), vec2(g.size().x + 6.0, 18.0)),
                        0.0,
                        BLEU,
                    );
                }
                p.galley(pos2(xt, (cy - g.size().y / 2.0).round()), g, couleur);
            }
        }
    }
    charger
}

/// Ce que le thread d'écoute envoie à la fenêtre (via le canal) :
///   Salon = nom du salon, Connectes = nombre de connectés, Admin = annonce, Expulse = on nous a mis dehors,
///   Message = texte normal, Deconnecte = la connexion s'est coupée.
enum Evenement {
    Salon(String),
    Connectes(usize),
    Admin(String),
    Expulse,
    Message(String),
    Deconnecte,
}

/// Transforme une ligne reçue du serveur en Evenement.
/// Les lignes « #... » sont des commandes du protocole ; tout le reste est un message normal.
/// `texte[7..]` = on saute les 7 premiers caractères, c'est-à-dire « #SALON » ou « #ADMIN » + l'espace.
fn evenement_depuis_ligne(texte: String) -> Evenement {
    if texte.starts_with("#SALON ") {
        Evenement::Salon(texte[7..].to_string())
    } else if texte.starts_with("#ADMIN ") {
        Evenement::Admin(texte[7..].to_string())
    } else if texte == "#EXPULSE" {
        Evenement::Expulse
    } else if texte.starts_with("#USERS ") {
        Evenement::Connectes(texte[7..].trim().parse().unwrap_or(0))
    } else {
        Evenement::Message(texte)
    }
}

/// L'état de toute l'application (egui redessine tout à chaque image, donc on garde tout ici).
/// Les champs sont regroupés : connexion, messages, serveurs enregistrés, menus, popup « Autre serveur »,
/// et enfin la connexion réseau (flux = pour ÉCRIRE au serveur, recepteur = pour LIRE ce que le thread a reçu).
struct App {
    ip: String,
    port: String,
    pseudo: String,
    erreur: String,
    saisie: String,
    messages: Vec<Message>,
    afficher_heure: bool,
    heure_secondes: bool,
    retour_ligne: bool,
    defil: Vec2,         // position de défilement de la zone de messages
    bas_colle: bool,     // true = la zone suit les nouveaux messages
    contenu_taille: Vec2,
    // serveurs enregistrés
    donnees: Donnees,
    ecran_serveurs: EcranServeurs,
    retour_liste: bool,
    selection: Selection,
    repliees: HashSet<String>,
    defil_liste: f32,
    liste_erreur: String,
    form_ip: String,
    form_port: String,
    form_machine: String,
    form_salon: String,
    form_erreur: String,
    renommer_texte: String,
    menu_ouvert: Option<usize>, // 1 = Édition, 2 = Recherche
    salon: String,
    nb_connectes: usize,
    adresse_actuelle: Option<SocketAddr>,
    popup_ouvert: bool,
    popup_ip: String,
    popup_port: String,
    popup_erreur: String,
    flux: Option<TcpStream>,
    recepteur: Option<Receiver<Evenement>>,
}

/// Valeurs de départ : IP 127.0.0.1 (cette machine), port 5000, rien de connecté.
impl Default for App {
    fn default() -> Self {
        App {
            ip: "127.0.0.1".to_string(),
            port: "5000".to_string(),
            pseudo: String::new(),
            erreur: String::new(),
            saisie: String::new(),
            messages: Vec::new(),
            afficher_heure: true,
            heure_secondes: true,
            retour_ligne: true,
            defil: Vec2::ZERO,
            bas_colle: true,
            contenu_taille: Vec2::ZERO,
            donnees: Donnees::default(),
            ecran_serveurs: EcranServeurs::Aucun,
            retour_liste: false,
            selection: Selection::Aucune,
            repliees: HashSet::new(),
            defil_liste: 0.0,
            liste_erreur: String::new(),
            form_ip: String::new(),
            form_port: String::new(),
            form_machine: String::new(),
            form_salon: String::new(),
            form_erreur: String::new(),
            renommer_texte: String::new(),
            menu_ouvert: None,
            salon: String::new(),
            nb_connectes: 0,
            adresse_actuelle: None,
            popup_ouvert: false,
            popup_ip: String::new(),
            popup_port: String::new(),
            popup_erreur: String::new(),
            flux: None,
            recepteur: None,
        }
    }
}

impl App {
    /// Transforme l'IP et le port tapés (du texte) en adresse réseau, ou en message d'erreur lisible.
    fn lire_adresse(ip_texte: &str, port_texte: &str) -> Result<SocketAddr, String> {
        let ip: IpAddr = ip_texte.trim().parse().map_err(|_| {
            format!("IP invalide : '{}' (exemple : 192.168.1.23)", ip_texte.trim())
        })?;
        let port: u16 = port_texte.trim().parse().map_err(|_| {
            format!(
                "Port invalide : '{}' (entier entre 0 et 65535 attendu)",
                port_texte.trim()
            )
        })?;
        Ok(SocketAddr::new(ip, port))
    }

    /// Ouvre une connexion et attend la réponse du serveur, SANS toucher à l'état de l'application :
    /// si ça échoue, l'ancienne connexion (s'il y en a une) reste intacte.
    /// Renvoie la connexion pour écrire + le canal pour lire.
    fn ouvrir_connexion(
        adresse: SocketAddr,
        pseudo: &str,
        ctx: &egui::Context,
    ) -> Result<(TcpStream, Receiver<Evenement>), String> {
        // Connexion avec délai maximum de 3 secondes. Attention : pendant ce temps la fenêtre est figée
        // (c'est une limite connue). Erreur 10061 sous Windows = personne n'écoute sur cette IP/ce port.
        let mut flux = TcpStream::connect_timeout(&adresse, Duration::from_secs(3)).map_err(|e| {
            format!(
                "Impossible de joindre {} : {}\nLe serveur est-il lancé ? L'IP et le port sont-ils corrects ?",
                adresse, e
            )
        })?;
        // Le protocole veut que la 1re ligne envoyée soit le pseudo.
        writeln!(flux, "{}", pseudo)
            .map_err(|_| "Connexion perdue pendant l'envoi du pseudo".to_string())?;

        let mut lecture = BufReader::new(
            flux.try_clone()
                .map_err(|e| format!("Clonage impossible : {}", e))?,
        );

        // Le serveur répond tout de suite : "#SALON nom" (accepté) ou "#REFUS raison".
        // On attend cette réponse AVANT de remplacer une éventuelle connexion existante.
        // On n'attend la réponse du serveur que 3 secondes, pour ne pas rester bloqué.
        let _ = flux.set_read_timeout(Some(Duration::from_secs(3)));
        let mut premiere = String::new();
        match lecture.read_line(&mut premiere) {
            Ok(0) => return Err("Le serveur a fermé la connexion sans répondre.".to_string()),
            Ok(_) => {}
            Err(_) => {
                return Err("Le serveur ne répond pas (délai dépassé). Est-il à jour ?".to_string())
            }
        }
        let premiere = premiere.trim_end().to_string();
        if let Some(raison) = premiere.strip_prefix("#REFUS ") {
            return Err(format!("Connexion refusée : {}", raison));
        }
        let _ = flux.set_read_timeout(None);

        // Le canal : `tx` (émetteur) part dans le thread d'écoute, `rx` (récepteur) reste à la fenêtre.
        // Ce qui est envoyé dans tx ressort dans rx, dans l'ordre.
        let (tx, rx) = channel();
        // la 1re ligne (normalement #SALON) est traitée comme toutes les suivantes
        let _ = tx.send(evenement_depuis_ligne(premiere));
        // Le thread d'écoute : il lit le serveur ligne par ligne, tant que la connexion vit.
        // `request_repaint` réveille la fenêtre pour qu'elle affiche le message sans attendre.
        let ctx = ctx.clone();
        thread::spawn(move || {
            for ligne in lecture.lines() {
                match ligne {
                    Ok(texte) => {
                        if tx.send(evenement_depuis_ligne(texte)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    // Erreur de lecture = connexion coupée : on sort de la boucle et on prévient la fenêtre (Deconnecte).
                    Err(_) => break,
                }
            }
            let _ = tx.send(Evenement::Deconnecte);
            ctx.request_repaint();
        });
        Ok((flux, rx))
    }

    /// Remplace l'ancienne connexion par la nouvelle et repart d'une zone de messages vide.
    fn installer(&mut self, flux: TcpStream, rx: Receiver<Evenement>, adresse: SocketAddr) {
        self.deconnecter();
        self.messages.clear();
        self.defil = Vec2::ZERO;
        self.bas_colle = true;
        self.messages
            .push(Message::nouveau(format!("*** Connecté à {} ***", adresse)));
        self.flux = Some(flux);
        self.recepteur = Some(rx);
        self.adresse_actuelle = Some(adresse);
    }

    /// Connexion depuis l'écran d'accueil : vérifie l'IP, le port et le pseudo, puis ouvre la connexion. Les erreurs s'affichent en rouge.
    fn connecter(&mut self, ctx: &egui::Context) {
        self.erreur.clear();
        let adresse = match Self::lire_adresse(&self.ip, &self.port) {
            Ok(a) => a,
            Err(e) => {
                self.erreur = e;
                return;
            }
        };
        let pseudo = self.pseudo.trim().to_string();
        if pseudo.is_empty() {
            self.erreur = "Le pseudo ne peut pas être vide".to_string();
            return;
        }
        match Self::ouvrir_connexion(adresse, &pseudo, ctx) {
            Ok((flux, rx)) => self.installer(flux, rx, adresse),
            Err(e) => self.erreur = e,
        }
    }

    /// Validation de la fenêtre « Autre serveur ». Si la nouvelle connexion échoue, on RESTE sur l'ancien salon
    /// et la fenêtre reste ouverte avec l'erreur.
    fn valider_popup(&mut self, ctx: &egui::Context) {
        self.popup_erreur.clear();
        let adresse = match Self::lire_adresse(&self.popup_ip, &self.popup_port) {
            Ok(a) => a,
            Err(e) => {
                self.popup_erreur = e;
                return;
            }
        };
        // déjà connecté à ce serveur : rien à faire
        if Some(adresse) == self.adresse_actuelle {
            self.popup_ouvert = false;
            return;
        }
        let pseudo = self.pseudo.trim().to_string();
        match Self::ouvrir_connexion(adresse, &pseudo, ctx) {
            Ok((flux, rx)) => {
                self.ip = self.popup_ip.trim().to_string();
                self.port = self.popup_port.trim().to_string();
                self.installer(flux, rx, adresse);
                self.popup_ouvert = false;
            }
            // échec : on reste connecté à l'ancien salon, la fenêtre reste ouverte
            Err(e) => self.popup_erreur = e,
        }
    }

    /// Dessine la fenêtre « Autre serveur » (IP + port) par-dessus le chat. Échap ou Annuler la ferme.
    fn afficher_popup(&mut self, ctx: &egui::Context) {
        if !self.popup_ouvert {
            return;
        }
        // voile transparent : bloque les clics sur la fenêtre derrière
        egui::Area::new(egui::Id::new("voile"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.allocate_response(ctx.screen_rect().size(), Sense::click_and_drag());
            });

        let mut valider = false;
        let mut annuler = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Area::new(egui::Id::new("popup_serveur"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let cadre = egui::Frame::none()
                    .fill(GRIS)
                    .inner_margin(egui::Margin::same(3.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        ui.set_width(320.0);

                        // barre de titre de la fenêtre
                        let (rect, _) = ui.allocate_exact_size(vec2(320.0, 20.0), Sense::hover());
                        degrade_h(ui.painter(), rect, TITRE_ACTIF_G, TITRE_ACTIF_D);
                        let police = egui::FontId::proportional(14.0);
                        let pos = pos2(rect.left() + 6.0, rect.center().y);
                        ui.painter()
                            .text(pos, Align2::LEFT_CENTER, "Autre serveur", police.clone(), BLANC);
                        ui.painter().text(
                            pos + vec2(1.0, 0.0),
                            Align2::LEFT_CENTER,
                            "Autre serveur",
                            police,
                            BLANC,
                        );

                        // contenu
                        egui::Frame::none()
                            .inner_margin(egui::Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.set_width(296.0);
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                ui.label("Adresse du serveur auquel te connecter :");

                                egui::Grid::new("popup_grille")
                                    .num_columns(2)
                                    .spacing([10.0, 10.0])
                                    .show(ui, |ui| {
                                        ui.label("IP du serveur :");
                                        champ98(ui, &mut self.popup_ip, 150.0, "");
                                        ui.end_row();

                                        ui.label("Port :");
                                        let r = champ98(ui, &mut self.popup_port, 150.0, "");
                                        if r.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        {
                                            valider = true;
                                        }
                                        ui.end_row();
                                    });

                                if !self.popup_erreur.is_empty() {
                                    ui.colored_label(Color32::from_rgb(170, 0, 0), &self.popup_erreur);
                                }
                                ui.horizontal(|ui| {
                                    if bouton98(ui, "Connecter", Some(vec2(100.0, 28.0))).clicked() {
                                        valider = true;
                                    }
                                    if bouton98(ui, "Annuler", Some(vec2(100.0, 28.0))).clicked() {
                                        annuler = true;
                                    }
                                });
                            });
                    });
                biseau(ui.painter(), net(cadre.response.rect), BLANC, NOIR, CLAIR, FONCE);
            });

        if annuler {
            self.popup_ouvert = false;
        } else if valider {
            self.valider_popup(ctx);
        }
    }

    /// Coupe la connexion et remet à zéro ce qui dépend du salon (nom, compteur, adresse).
    fn deconnecter(&mut self) {
        if let Some(flux) = self.flux.take() {
            let _ = flux.shutdown(Shutdown::Both);
        }
        self.recepteur = None;
        self.salon.clear();
        self.nb_connectes = 0;
        self.adresse_actuelle = None;
    }

    /// Envoie le texte saisi au serveur (une ligne). S'il n'y arrive pas, la connexion est considérée perdue.
    /// Notre propre message est ajouté tout de suite à l'écran (« Moi : ... ») : le serveur ne nous le renvoie pas.
    fn envoyer(&mut self) {
        let texte = self.saisie.trim().to_string();
        if texte.is_empty() {
            return;
        }
        let ok = match self.flux.as_mut() {
            Some(f) => writeln!(f, "{}", texte).is_ok(),
            None => false,
        };
        if ok {
            self.messages
                .push(Message::nouveau(format!("Moi : {}", texte)));
            self.saisie.clear();
        } else {
            self.deconnecter();
            self.erreur = "Connexion perdue : impossible d'envoyer le message".to_string();
        }
    }

    /// Prépare l'application au démarrage : charge les serveurs enregistrés.
    fn nouveau() -> Self {
        let (donnees, message) = charger_donnees();
        App {
            donnees,
            liste_erreur: message,
            ..App::default()
        }
    }

    /// Sauvegarde serveurs.json ; l'erreur éventuelle s'affiche dans la liste.
    fn enregistrer(&mut self) {
        match sauvegarder_donnees(&self.donnees) {
            Ok(()) => self.liste_erreur.clear(),
            Err(e) => self.liste_erreur = e,
        }
    }

    /// Contenu du menu « Fichier » : sauvegarder le serveur actuel (grisé si on n'est pas connecté) ou en charger un.
    fn contenu_menu_fichier(&mut self, ui: &mut Ui, choix_fait: &mut bool) {
        let connecte = self.flux.is_some() && self.adresse_actuelle.is_some();
        if entree98(ui, "Sauvegarder ce serveur...", Marque::Aucune, connecte).clicked() {
            self.ouvrir_ajout_depuis_connexion();
            *choix_fait = true;
        }
        separateur98(ui);
        if entree98(ui, "Charger un serveur...", Marque::Aucune, true).clicked() {
            self.popup_ouvert = false;
            self.defil_liste = 0.0;
            self.ecran_serveurs = EcranServeurs::Liste;
            *choix_fait = true;
        }
    }

    /// « Sauvegarder ce serveur » : le formulaire s'ouvre avec l'IP, le port et le nom du salon déjà remplis.
    fn ouvrir_ajout_depuis_connexion(&mut self) {
        if let Some(a) = self.adresse_actuelle {
            let ip = a.ip().to_string();
            self.form_machine = self
                .donnees
                .machines
                .iter()
                .find(|m| m.ip == ip)
                .map(|m| m.nom.clone())
                .unwrap_or_default();
            self.form_ip = ip;
            self.form_port = a.port().to_string();
            self.form_salon = self.salon.clone();
            self.form_erreur.clear();
            self.popup_ouvert = false;
            self.retour_liste = false;
            self.ecran_serveurs = EcranServeurs::Ajout;
        }
    }

    /// Bouton « Ajouter » de la liste : on part de la machine sélectionnée, s'il y en a une.
    fn ouvrir_ajout_depuis_liste(&mut self) {
        let machine = match self.selection {
            Selection::Machine(i) | Selection::Salle(i, _) => self.donnees.machines.get(i).cloned(),
            Selection::Aucune => None,
        };
        self.form_ip = machine.as_ref().map(|m| m.ip.clone()).unwrap_or_default();
        self.form_machine = machine.map(|m| m.nom).unwrap_or_default();
        self.form_port = "5000".to_string();
        self.form_salon.clear();
        self.form_erreur.clear();
        self.retour_liste = true;
        self.ecran_serveurs = EcranServeurs::Ajout;
    }

    /// Enregistre le formulaire : crée la machine si son IP est nouvelle, puis ajoute la salle.
    /// Si le port existe déjà pour cette machine, on met à jour le nom au lieu de créer un doublon.
    fn valider_ajout(&mut self) {
        let adresse = match Self::lire_adresse(&self.form_ip, &self.form_port) {
            Ok(a) => a,
            Err(e) => {
                self.form_erreur = e;
                return;
            }
        };
        let ip = adresse.ip().to_string();
        let port = adresse.port();
        let nom_machine = self.form_machine.trim().to_string();
        let nom_salon = if self.form_salon.trim().is_empty() {
            "Salon sans nom".to_string()
        } else {
            self.form_salon.trim().to_string()
        };

        // la machine existe déjà ? sinon on la crée
        let i = match self.donnees.machines.iter().position(|m| m.ip == ip) {
            Some(i) => i,
            None => {
                self.donnees.machines.push(Machine {
                    ip: ip.clone(),
                    nom: String::new(),
                    salles: Vec::new(),
                });
                self.donnees.machines.len() - 1
            }
        };
        let machine = &mut self.donnees.machines[i];
        if !nom_machine.is_empty() {
            machine.nom = nom_machine;
        }
        // le port existe déjà ? on met le nom à jour au lieu de créer un doublon
        match machine.salles.iter().position(|s| s.port == port) {
            Some(k) => machine.salles[k].nom = nom_salon,
            None => {
                machine.salles.push(Salle { port, nom: nom_salon });
                machine.salles.sort_by_key(|s| s.port);
            }
        }
        let j = machine.salles.iter().position(|s| s.port == port).unwrap_or(0);

        self.repliees.remove(&ip);
        self.selection = Selection::Salle(i, j);
        self.enregistrer();
        self.ecran_serveurs = if self.retour_liste {
            EcranServeurs::Liste
        } else {
            EcranServeurs::Aucun
        };
    }

    /// Prépare « Renommer » avec le nom actuel de la ligne choisie (machine ou salle).
    fn ouvrir_renommer(&mut self) {
        let nom = match self.selection {
            Selection::Machine(i) => self.donnees.machines.get(i).map(|m| m.nom.clone()),
            Selection::Salle(i, j) => self
                .donnees
                .machines
                .get(i)
                .and_then(|m| m.salles.get(j))
                .map(|s| s.nom.clone()),
            Selection::Aucune => None,
        };
        match nom {
            Some(n) => {
                self.renommer_texte = n;
                self.liste_erreur.clear();
                self.ecran_serveurs = EcranServeurs::Renommer;
            }
            None => self.liste_erreur = "Sélectionne d'abord une ligne dans la liste.".to_string(),
        }
    }

    /// Applique le nouveau nom à la machine ou à la salle sélectionnée.
    fn valider_renommer(&mut self) {
        let nouveau = self.renommer_texte.trim().to_string();
        match self.selection {
            Selection::Machine(i) => {
                if let Some(m) = self.donnees.machines.get_mut(i) {
                    m.nom = nouveau;
                }
            }
            Selection::Salle(i, j) => {
                if let Some(s) = self
                    .donnees
                    .machines
                    .get_mut(i)
                    .and_then(|m| m.salles.get_mut(j))
                {
                    s.nom = nouveau;
                }
            }
            Selection::Aucune => {}
        }
        self.enregistrer();
        self.ecran_serveurs = EcranServeurs::Liste;
    }

    /// Supprime la ligne choisie. Pas de confirmation (limite connue). Sans sélection : message d'erreur.
    fn supprimer_selection(&mut self) {
        match self.selection {
            Selection::Machine(i) if i < self.donnees.machines.len() => {
                self.donnees.machines.remove(i);
            }
            Selection::Salle(i, j) => {
                if let Some(m) = self.donnees.machines.get_mut(i) {
                    if j < m.salles.len() {
                        m.salles.remove(j);
                    }
                }
            }
            _ => {
                self.liste_erreur = "Sélectionne d'abord une ligne dans la liste.".to_string();
                return;
            }
        }
        self.selection = Selection::Aucune;
        self.enregistrer();
    }

    /// Double-clic sur une salle, ou bouton « Aller ».
    ///   - déjà connecté : on passe par la fenêtre « Autre serveur » (en cas d'échec, on reste sur l'ancien salon)
    ///   - pas connecté  : on remplit juste l'IP et le port de l'écran d'accueil
    fn charger_serveur(&mut self, ctx: &egui::Context, i: usize, j: usize) {
        let (ip, port) = match self.donnees.machines.get(i) {
            Some(m) => match m.salles.get(j) {
                Some(s) => (m.ip.clone(), s.port),
                None => return,
            },
            None => return,
        };
        if self.flux.is_some() {
            self.popup_ip = ip;
            self.popup_port = port.to_string();
            self.popup_erreur.clear();
            self.valider_popup(ctx);
            if self.popup_erreur.is_empty() {
                self.ecran_serveurs = EcranServeurs::Aucun;
            } else {
                self.liste_erreur = self.popup_erreur.clone();
            }
        } else {
            self.ip = ip;
            self.port = port.to_string();
            self.ecran_serveurs = EcranServeurs::Aucun;
        }
    }

    /// Affiche la fenêtre ouverte parmi : la liste des serveurs, le formulaire d'ajout, « Renommer ».
    /// Même schéma partout : on dessine la fenêtre en notant sur quoi l'utilisateur a cliqué,
    /// puis seulement après on applique l'action (on ne modifie pas l'état pendant le dessin).
    fn afficher_fenetres_serveurs(&mut self, ctx: &egui::Context) {
        let echap = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let rouge = Color32::from_rgb(170, 0, 0);

        match self.ecran_serveurs {
            EcranServeurs::Aucun => {}

            // ---------- la liste (arbre) ----------
            EcranServeurs::Liste => {
                let mut charger: Option<(usize, usize)> = None;
                // Bouton cliqué dans la liste : 1 = Ajouter, 2 = Supprimer, 3 = Renommer, 4 = Aller.
                let mut action = 0;
                let croix = fenetre98(
                    ctx,
                    "fen_liste",
                    "Charger un serveur",
                    220.0,
                    Align2::LEFT_TOP,
                    vec2(6.0, 6.0),
                    |ui| {
                        egui::Frame::none()
                            .inner_margin(egui::Margin::same(6.0))
                            .show(ui, |ui| {
                                ui.set_width(208.0);
                                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                                let (zone, _) =
                                    ui.allocate_exact_size(vec2(208.0, 240.0), Sense::hover());
                                liste_defilante98(ui, zone, &mut self.defil_liste, |ui| {
                                    charger = dessiner_arbre(
                                        ui,
                                        &self.donnees,
                                        &mut self.selection,
                                        &mut self.repliees,
                                    );
                                });
                                if !self.liste_erreur.is_empty() {
                                    ui.add_space(6.0);
                                    ui.colored_label(rouge, &self.liste_erreur);
                                }
                                ui.add_space(6.0);
                                // Supprimer et Renommer sont grisés sans sélection ; « Aller » demande une SALLE sélectionnée (un port).
                                let a_selection = self.selection != Selection::Aucune;
                                let salle_choisie = matches!(self.selection, Selection::Salle(..));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                                    let t = vec2(68.0, 28.0);
                                    if bouton98(ui, "Ajouter", Some(t)).clicked() {
                                        action = 1;
                                    }
                                    if bouton98_etat(ui, "Supprimer", Some(t), a_selection).clicked() {
                                        action = 2;
                                    }
                                    if bouton98_etat(ui, "Renommer", Some(t), a_selection).clicked() {
                                        action = 3;
                                    }
                                });
                                ui.add_space(4.0);
                                // "Aller" : seulement quand une salle (un port) est sélectionnée
                                if bouton98_etat(ui, "Aller", Some(vec2(208.0, 28.0)), salle_choisie).clicked() {
                                    action = 4;
                                }
                            });
                    },
                );
                if croix || echap {
                    self.ecran_serveurs = EcranServeurs::Aucun;
                } else if let Some((i, j)) = charger {
                    self.charger_serveur(ctx, i, j);
                } else {
                    match action {
                        1 => self.ouvrir_ajout_depuis_liste(),
                        2 => self.supprimer_selection(),
                        3 => self.ouvrir_renommer(),
                        4 => {
                            if let Selection::Salle(i, j) = self.selection {
                                self.charger_serveur(ctx, i, j);
                            }
                        }
                        _ => {}
                    }
                }
            }

            // ---------- ajout / sauvegarde ----------
            EcranServeurs::Ajout => {
                let mut valider = false;
                let mut annuler = false;
                let croix = fenetre98(
                    ctx,
                    "fen_ajout",
                    "Sauvegarder un serveur",
                    340.0,
                    Align2::CENTER_CENTER,
                    vec2(0.0, 0.0),
                    |ui| {
                        egui::Frame::none()
                            .inner_margin(egui::Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.set_width(316.0);
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                egui::Grid::new("ajout_grille")
                                    .num_columns(2)
                                    .spacing([10.0, 10.0])
                                    .show(ui, |ui| {
                                        ui.label("IP du serveur :");
                                        champ98(ui, &mut self.form_ip, 150.0, "");
                                        ui.end_row();
                                        ui.label("Port :");
                                        champ98(ui, &mut self.form_port, 150.0, "");
                                        ui.end_row();
                                        ui.label("Nom de la machine :");
                                        champ98(ui, &mut self.form_machine, 150.0, "facultatif");
                                        ui.end_row();
                                        ui.label("Nom du salon :");
                                        let r = champ98(ui, &mut self.form_salon, 150.0, "Salon sans nom");
                                        if r.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        {
                                            valider = true;
                                        }
                                        ui.end_row();
                                    });
                                if !self.form_erreur.is_empty() {
                                    ui.colored_label(rouge, &self.form_erreur);
                                }
                                ui.horizontal(|ui| {
                                    if bouton98(ui, "Enregistrer", Some(vec2(110.0, 28.0))).clicked() {
                                        valider = true;
                                    }
                                    if bouton98(ui, "Annuler", Some(vec2(110.0, 28.0))).clicked() {
                                        annuler = true;
                                    }
                                });
                            });
                    },
                );
                if croix || annuler || echap {
                    self.ecran_serveurs = if self.retour_liste {
                        EcranServeurs::Liste
                    } else {
                        EcranServeurs::Aucun
                    };
                } else if valider {
                    self.valider_ajout();
                }
            }

            // ---------- renommer ----------
            EcranServeurs::Renommer => {
                let mut valider = false;
                let mut annuler = false;
                let croix = fenetre98(
                    ctx,
                    "fen_renommer",
                    "Renommer",
                    300.0,
                    Align2::CENTER_CENTER,
                    vec2(0.0, 0.0),
                    |ui| {
                        egui::Frame::none()
                            .inner_margin(egui::Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.set_width(276.0);
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                ui.label("Nouveau nom :");
                                let r = champ98(ui, &mut self.renommer_texte, 250.0, "");
                                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                    valider = true;
                                }
                                ui.horizontal(|ui| {
                                    if bouton98(ui, "Valider", Some(vec2(100.0, 28.0))).clicked() {
                                        valider = true;
                                    }
                                    if bouton98(ui, "Annuler", Some(vec2(100.0, 28.0))).clicked() {
                                        annuler = true;
                                    }
                                });
                            });
                    },
                );
                if croix || annuler || echap {
                    self.ecran_serveurs = EcranServeurs::Liste;
                } else if valider {
                    self.valider_renommer();
                }
            }
        }
    }

    /// Contenu du menu « Édition » : affichage de l'heure (avec précision seconde / minute) et retour à la ligne.
    fn contenu_menu_edition(&mut self, ui: &mut Ui, choix_fait: &mut bool) {
        categorie98(ui, "Message");
        let marque = if self.afficher_heure { Marque::Coche } else { Marque::Aucune };
        if entree98(ui, "Afficher l'heure", marque, true).clicked() {
            self.afficher_heure = !self.afficher_heure;
            *choix_fait = true;
        }
        separateur98(ui);
        let marque = if self.heure_secondes { Marque::Radio } else { Marque::Aucune };
        if entree98(ui, "Précision à la seconde", marque, self.afficher_heure).clicked() {
            self.heure_secondes = true;
            *choix_fait = true;
        }
        let marque = if !self.heure_secondes { Marque::Radio } else { Marque::Aucune };
        if entree98(ui, "Précision à la minute", marque, self.afficher_heure).clicked() {
            self.heure_secondes = false;
            *choix_fait = true;
        }
        separateur98(ui);
        categorie98(ui, "Affichage");
        let marque = if self.retour_ligne { Marque::Coche } else { Marque::Aucune };
        if entree98(ui, "Retour à la ligne", marque, true).clicked() {
            self.retour_ligne = !self.retour_ligne;
            *choix_fait = true;
        }
    }

    /// Contenu du menu « Recherche » : la recherche de message n'est pas faite (grisée) ; « Autre serveur... » ouvre la fenêtre de connexion.
    fn contenu_menu_recherche(&mut self, ui: &mut Ui, choix_fait: &mut bool) {
        // TODO : la recherche dans les messages (grisée pour l'instant)
        entree98(ui, "Rechercher un message (bientôt)", Marque::Aucune, false);
        separateur98(ui);
        // "Autre serveur" : ouvre une fenêtre, on ne coupe rien tant qu'on n'a pas validé
        if entree98(ui, "Autre serveur...", Marque::Aucune, self.flux.is_some()).clicked() {
            self.popup_ip = self.ip.clone();
            self.popup_port = self.port.clone();
            self.popup_erreur.clear();
            self.popup_ouvert = true;
            *choix_fait = true;
        }
    }

    /// Gère le menu déroulant ouvert (Fichier, Édition ou Recherche ; « Aide » est vide pour l'instant).
    /// Un clic sur un menu l'ouvre, un 2e clic le ferme ; un clic ailleurs le ferme aussi.
    fn gerer_menus(&mut self, ctx: &egui::Context, rects: &[Rect; 4], clic: Option<usize>) {
        if let Some(i) = clic {
            // i < 3 : le 4e menu (Aide) n'a pas de contenu, on ne l'ouvre pas.
            if i < 3 && self.menu_ouvert != Some(i) {
                self.menu_ouvert = Some(i);
            } else {
                self.menu_ouvert = None;
            }
        }
        let i = match self.menu_ouvert {
            Some(i) => i,
            None => return,
        };
        let ancre = rects[i];

        let mut choix_fait = false;
        let zone = egui::Area::new(egui::Id::new("menu_deroulant"))
            .order(egui::Order::Foreground)
            .fixed_pos(ancre.left_bottom())
            .show(ctx, |ui| {
                let cadre = egui::Frame::none()
                    .fill(GRIS)
                    .inner_margin(egui::Margin::same(3.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        match i {
                            0 => self.contenu_menu_fichier(ui, &mut choix_fait),
                            1 => self.contenu_menu_edition(ui, &mut choix_fait),
                            _ => self.contenu_menu_recherche(ui, &mut choix_fait),
                        }
                    });
                // bord en relief autour du menu
                biseau(ui.painter(), net(cadre.response.rect), BLANC, NOIR, CLAIR, FONCE);
            })
            .response
            .rect;

        if choix_fait {
            self.menu_ouvert = None;
        } else if ctx.input(|i| i.pointer.primary_pressed()) {
            // clic en dehors du menu : on le ferme
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if !zone.contains(pos) && !ancre.contains(pos) {
                    self.menu_ouvert = None;
                }
            }
        }
    }

    /// Écran d'accueil : IP, port, pseudo et bouton « Se connecter » (Entrée dans le dernier champ marche aussi).
    fn ecran_connexion(&mut self, ctx: &egui::Context) {
        let mut clic = false;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(20.0);
            ui.heading("Connexion au serveur");
            ui.add_space(15.0);

            egui::Grid::new("formulaire")
                .num_columns(2)
                .spacing([10.0, 10.0])
                .show(ui, |ui| {
                    ui.label("IP du serveur :");
                    champ98(ui, &mut self.ip, 220.0, "");
                    ui.end_row();

                    ui.label("Port :");
                    champ98(ui, &mut self.port, 220.0, "");
                    ui.end_row();

                    ui.label("Pseudo :");
                    let r = champ98(ui, &mut self.pseudo, 220.0, "");
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        clic = true;
                    }
                    ui.end_row();
                });

            ui.add_space(15.0);
            if bouton98(ui, "Se connecter", Some(vec2(160.0, 32.0))).clicked() {
                clic = true;
            }

            if !self.erreur.is_empty() {
                ui.add_space(15.0);
                ui.colored_label(Color32::from_rgb(170, 0, 0), &self.erreur);
            }
        });
        if clic {
            self.connecter(ctx);
        }
    }

    /// Écran de chat : en haut « Connecté en tant que ... » + compteur + bouton Se déconnecter,
    /// en bas la saisie + Envoyer, au milieu la zone de messages avec ses barres de défilement.
    fn ecran_chat(&mut self, ctx: &egui::Context) {
        let mut quitter = false;
        let mut envoi = false;

        egui::TopBottomPanel::top("haut").show(ctx, |ui| {
            ui.horizontal(|ui| {
                // place réservée à droite : bouton + compteur + espaces
                let police = egui::TextStyle::Button.resolve(ui.style());
                let larg_bouton = ui
                    .painter()
                    .layout_no_wrap("Se déconnecter".to_string(), police, NOIR)
                    .size()
                    .x
                    + 28.0;
                let larg_compteur = largeur_compteur(ui, self.nb_connectes);
                let espace = ui.spacing().item_spacing.x;

                ui.label("Connecté en tant que");
                let dispo = ui.available_width() - larg_bouton - larg_compteur - 2.0 * espace - 4.0;
                etiquette_creuse98(ui, self.pseudo.trim(), dispo.max(30.0));
                // de droite à gauche : bouton, puis compteur de connectés
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if bouton98(ui, "Se déconnecter", None).clicked() {
                        quitter = true;
                    }
                    compteur98(ui, self.nb_connectes);
                });
            });
        });

        egui::TopBottomPanel::bottom("bas").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let largeur = (ui.available_width() - 130.0).max(50.0);
                let r = champ98(ui, &mut self.saisie, largeur, "Écris ton message...");
                let entree = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let clic = bouton98(ui, "Envoyer", Some(vec2(90.0, 28.0))).clicked();
                if entree || clic {
                    envoi = true;
                    r.request_focus();
                }
            });
            ui.add_space(4.0);
        });

        let format_heure = if self.heure_secondes { "%H:%M:%S" } else { "%H:%M" };
        let afficher_heure = self.afficher_heure;
        let retour_ligne = self.retour_ligne;
        let cadre = egui::Frame::none().fill(GRIS).inner_margin(6.0);
        egui::CentralPanel::default().frame(cadre).show(ctx, |ui| {
            let zone = net(ui.max_rect());
            ui.painter().rect_filled(zone, 0.0, BLANC);
            creux98(ui.painter(), zone);

            // --- découpage : zone de texte + barre verticale (+ barre horizontale si besoin)
            let interieur = zone.shrink(2.0);
            let larg_vue = interieur.width() - LB - 4.0;
            // La barre horizontale n'apparaît que sans retour à la ligne ET si une ligne dépasse de la zone.
            let horiz = !retour_ligne && self.contenu_taille.x > larg_vue + 0.5;
            let bas_vue = interieur.max.y - if horiz { LB } else { 0.0 };
            let vue = Rect::from_min_max(interieur.min, pos2(interieur.max.x - LB, bas_vue));
            let rect_v = Rect::from_min_max(pos2(interieur.max.x - LB, interieur.min.y), pos2(interieur.max.x, bas_vue));
            let rect_h = Rect::from_min_max(pos2(interieur.min.x, bas_vue), pos2(vue.max.x, interieur.max.y));

            // --- les messages, dans une zone dont les barres natives sont cachées
            // Les barres natives d'egui sont cachées (AlwaysHidden) : on garde la position de défilement dans
            // `self.defil` et on dessine nous-mêmes des barres Windows 98 (barre98).
            let defil = self.defil;
            let sortie = ui
                .allocate_ui_at_rect(vue.shrink(2.0), |ui| {
                    egui::ScrollArea::new([!retour_ligne, true])
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .drag_to_scroll(false)
                        .scroll_offset(defil)
                        .show(ui, |ui| {
                            for m in &self.messages {
                                let couleur = if m.texte.starts_with("***") {
                                    FONCE
                                } else if m.texte.starts_with("Moi :") {
                                    Color32::from_rgb(0, 0, 160)
                                } else {
                                    NOIR
                                };
                                let ligne = if afficher_heure {
                                    format!("[{}] {}", m.heure.format(format_heure), m.texte)
                                } else {
                                    m.texte.clone()
                                };
                                let texte_riche = if m.admin {
                                    // gros message rouge signé Administrateur
                                    egui::RichText::new(ligne)
                                        .color(Color32::from_rgb(200, 0, 0))
                                        .size(18.0)
                                        .strong()
                                } else {
                                    egui::RichText::new(ligne).color(couleur)
                                };
                                let mode = if retour_ligne {
                                    egui::TextWrapMode::Wrap
                                } else {
                                    egui::TextWrapMode::Extend
                                };
                                ui.add(
                                    egui::Label::new(texte_riche).wrap_mode(mode),
                                );
                            }
                        })
                })
                .inner;

            // --- position de défilement et taille du contenu
            let contenu = sortie.content_size;
            let vue_t = sortie.inner_rect.size();
            // max_off = jusqu'où on peut défiler (taille du contenu - taille visible, jamais négatif).
            let max_off = vec2(
                (contenu.x - vue_t.x).max(0.0),
                (contenu.y - vue_t.y).max(0.0),
            );
            let mut off = sortie.state.offset;
            // si l'utilisateur a remonté (molette), on arrête de suivre les nouveaux messages
            if off.y < self.defil.y - 0.5 {
                self.bas_colle = false;
            }
            // Zone « collée en bas » : elle suit les nouveaux messages tant que l'utilisateur n'a pas remonté.
            if self.bas_colle {
                off.y = max_off.y;
            }

            // --- barres de défilement
            // Chaque barre a son identifiant (id_salt) : sinon egui signale « Second use of widget ID ».
            barre98(ui, "barre_messages", rect_v, true, &mut off.y, max_off.y, contenu.y, vue_t.y);
            if horiz {
                barre98(ui, "barre_messages", rect_h, false, &mut off.x, max_off.x, contenu.x, vue_t.x);
                // petit carré gris dans le coin
                let coin = Rect::from_min_max(pos2(vue.max.x, bas_vue), interieur.max);
                ui.painter().rect_filled(coin, 0.0, GRIS);
            } else {
                off.x = 0.0;
            }

            self.bas_colle = off.y >= max_off.y - 0.5;
            if (off - sortie.state.offset).length() > 0.5 {
                ctx.request_repaint();
            }
            self.defil = off;
            self.contenu_taille = contenu;
        });

        if envoi {
            self.envoyer();
        }
        if quitter {
            self.deconnecter();
            self.erreur = "Déconnecté.".to_string();
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Récupérer ce que le thread d'écoute a reçu
        // Étape 1 : on vide le canal. try_recv ne bloque jamais : s'il n'y a rien, on passe tout de suite.
        let mut perdu = false;
        let mut expulse = false;
        if let Some(rx) = &self.recepteur {
            while let Ok(evt) = rx.try_recv() {
                match evt {
                    Evenement::Connectes(n) => self.nb_connectes = n,
                    Evenement::Salon(nom) => {
                        self.messages
                            .push(Message::nouveau(format!("*** Salon : {} ***", nom)));
                        self.salon = nom;
                    }
                    Evenement::Admin(t) => self.messages.push(Message::admin(t)),
                    // Expulsion ou coupure : on sort de la boucle, la déconnexion est traitée juste après.
                    Evenement::Expulse => {
                        expulse = true;
                        break;
                    }
                    Evenement::Message(t) => self.messages.push(Message::nouveau(t)),
                    Evenement::Deconnecte => {
                        perdu = true;
                        break;
                    }
                }
            }
        }
        if expulse {
            self.popup_ouvert = false;
            self.deconnecter();
            self.erreur = "Tu as été expulsé du salon par l'administrateur.".to_string();
        } else if perdu {
            self.popup_ouvert = false;
            self.deconnecter();
            self.erreur = "Connexion perdue : le serveur s'est arrêté.".to_string();
        }

        // 2. Barre de titre en dégradé (change quand la fenêtre perd le focus)
        // Fenêtre active = barre de titre bleue ; inactive = grise.
        let active = ctx.input(|i| i.focused);
        // nom de la machine (si enregistré, sinon son IP) / nom du salon
        let titre = if self.flux.is_none() {
            "Non connecté".to_string()
        } else {
            let machine = self
                .adresse_actuelle
                .map(|a| {
                    let ip = a.ip().to_string();
                    self.donnees
                        .machines
                        .iter()
                        .find(|m| m.ip == ip)
                        .filter(|m| !m.nom.trim().is_empty())
                        .map(|m| m.nom.clone())
                        .unwrap_or_else(|| ip.clone())
                })
                .unwrap_or_default();
            if self.salon.is_empty() {
                machine
            } else {
                format!("{} / {}", machine, self.salon)
            }
        };
        egui::TopBottomPanel::top("titre")
            .frame(egui::Frame::none())
            .show_separator_line(false)
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                let (g, d, texte) = if active {
                    (TITRE_ACTIF_G, TITRE_ACTIF_D, BLANC)
                } else {
                    (TITRE_INACTIF_G, TITRE_INACTIF_D, GRIS)
                };
                degrade_h(ui.painter(), rect, g, d);
                // texte "gras" : écrit deux fois, décalé d'un pixel
                let police = egui::FontId::proportional(14.0);
                let pos = pos2(rect.left() + 6.0, rect.center().y);
                ui.painter()
                    .text(pos, Align2::LEFT_CENTER, titre.as_str(), police.clone(), texte);
                ui.painter().text(
                    pos + vec2(1.0, 0.0),
                    Align2::LEFT_CENTER,
                    titre.as_str(),
                    police,
                    texte,
                );
            });

        // 3. Barre de menus (Fichier et Aide : rien pour l'instant)
        let noms = ["Fichier", "Édition", "Recherche", "Aide"];
        let mut rects = [Rect::NOTHING; 4];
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
                // trait de séparation en relief sous les menus
                ui.add_space(2.0);
                let y = ui.cursor().top();
                let (x0, x1) = (ui.max_rect().left() - 2.0, ui.max_rect().right() + 2.0);
                trait_h(ui.painter(), x0, x1, y, FONCE);
                trait_h(ui.painter(), x0, x1, y + 1.0, BLANC);
                ui.add_space(2.0);
            });
        self.gerer_menus(ctx, &rects, clic);

        // 4. Afficher le bon écran
        if self.flux.is_some() {
            self.ecran_chat(ctx);
        } else {
            self.ecran_connexion(ctx);
        }

        // 5. Fenêtre "Autre serveur" (par-dessus le reste)
        self.afficher_popup(ctx);

        // 6. Fenêtres des serveurs enregistrés (liste, ajout, renommer)
        self.afficher_fenetres_serveurs(ctx);
    }
}

/// Point d'entrée : crée la fenêtre (480x560), applique le thème Windows 98 puis lance l'application.
/// Le titre de la VRAIE fenêtre reste « Messagerie interne » ; la barre bleue dessinée dedans affiche
/// « machine / salon ».
fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([480.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Messagerie interne",
        options,
        Box::new(|cc| {
            style_win98(&cc.egui_ctx);
            Ok(Box::new(App::nouveau()))
        }),
    )
}