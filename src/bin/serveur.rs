use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

type Clients = Arc<Mutex<Vec<(String, TcpStream)>>>;

fn diffuser(clients: &Clients, expediteur: &str, texte: &str) {
    let mut liste = clients.lock().unwrap();
    for (pseudo, flux) in liste.iter_mut() {
        if pseudo != expediteur {
            writeln!(flux, "{}", texte).ok();
        }
    }
}

fn gerer_client(flux: TcpStream, clients: Clients) {
    let mut lecteur = BufReader::new(flux.try_clone().expect("Clonage impossible"));

    let mut pseudo = String::new();
    if lecteur.read_line(&mut pseudo).unwrap_or(0) == 0 {
        return;
    }
    let pseudo = pseudo.trim().to_string();

    clients
        .lock()
        .unwrap()
        .push((pseudo.clone(), flux.try_clone().unwrap()));
    println!("{} a rejoint le chat", pseudo);
    diffuser(&clients, &pseudo, &format!("*** {} a rejoint le chat ***", pseudo));

    for ligne in lecteur.lines() {
        match ligne {
            Ok(texte) => {
                println!("{} : {}", pseudo, texte);
                diffuser(&clients, &pseudo, &format!("{} : {}", pseudo, texte));
            }
            Err(_) => break,
        }
    }

    // Le client est parti : on le retire de la liste
    clients.lock().unwrap().retain(|(p, _)| p != &pseudo);
    println!("{} s'est déconnecté", pseudo);
    diffuser(&clients, &pseudo, &format!("*** {} est parti ***", pseudo));
}

fn main() {
    let listener = TcpListener::bind("0.0.0.0:5000")
        .expect("Impossible d'ouvrir le port 5000 (déjà utilisé ?)");
    println!("Serveur en écoute sur le port 5000");

    let clients: Clients = Arc::new(Mutex::new(Vec::new()));

    for connexion in listener.incoming() {
        match connexion {
            Ok(flux) => {
                println!("Nouvelle connexion : {:?}", flux.peer_addr());
                let clients = Arc::clone(&clients);
                thread::spawn(move || gerer_client(flux, clients));
            }
            Err(e) => println!("Connexion refusée : {}", e),
        }
    }
}