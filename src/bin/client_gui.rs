use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, Painter, Rect, Response, Sense, Ui, Vec2};
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::Duration;

// ===== Palette Windows 9x =====
const GRIS: Color32 = Color32::from_rgb(192, 192, 192);
const CLAIR: Color32 = Color32::from_rgb(223, 223, 223);
const FONCE: Color32 = Color32::from_rgb(128, 128, 128);
const NOIR: Color32 = Color32::from_rgb(10, 10, 10);
const BLANC: Color32 = Color32::WHITE;
const BLEU: Color32 = Color32::from_rgb(0, 0, 128);
// Dégradés de la barre de titre (fenêtre active / inactive)
const TITRE_ACTIF_G: Color32 = Color32::from_rgb(0x00, 0x00, 0x80);
const TITRE_ACTIF_D: Color32 = Color32::from_rgb(0x10, 0x84, 0xD0);
const TITRE_INACTIF_G: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
const TITRE_INACTIF_D: Color32 = Color32::from_rgb(0xB5, 0xB5, 0xB5);

// ===== Briques de dessin "pixel" =====
fn net(r: Rect) -> Rect {
    // arrondit aux pixels entiers pour avoir des traits nets
    Rect::from_min_max(r.min.round(), r.max.round())
}

fn trait_h(p: &Painter, x0: f32, x1: f32, y: f32, c: Color32) {
    p.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + 1.0)), 0.0, c);
}

fn trait_v(p: &Painter, x: f32, y0: f32, y1: f32, c: Color32) {
    p.rect_filled(Rect::from_min_max(pos2(x, y0), pos2(x + 1.0, y1)), 0.0, c);
}

fn pixel(p: &Painter, x: f32, y: f32) {
    p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(1.0, 1.0)), 0.0, NOIR);
}

// Double contour de 1 pixel : 2 couleurs pour haut/gauche, 2 pour bas/droite
fn biseau(p: &Painter, r: Rect, hg_ext: Color32, bd_ext: Color32, hg_int: Color32, bd_int: Color32) {
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    // contour intérieur
    trait_h(p, l + 1.0, rt - 1.0, t + 1.0, hg_int);
    trait_v(p, l + 1.0, t + 1.0, b - 1.0, hg_int);
    trait_h(p, l + 1.0, rt - 1.0, b - 2.0, bd_int);
    trait_v(p, rt - 2.0, t + 1.0, b - 1.0, bd_int);
    // contour extérieur
    trait_h(p, l, rt, t, hg_ext);
    trait_v(p, l, t, b, hg_ext);
    trait_h(p, l, rt, b - 1.0, bd_ext);
    trait_v(p, rt - 1.0, t, b, bd_ext);
}

// Cadre "creux" (champs de saisie, zone de messages)
fn creux98(p: &Painter, r: Rect) {
    biseau(p, r, FONCE, BLANC, NOIR, CLAIR);
}

// Rectangle en pointillés (1 pixel sur 2)
fn pointille(p: &Painter, r: Rect) {
    let mut x = r.left();
    while x < r.right() {
        pixel(p, x, r.top());
        pixel(p, x, r.bottom() - 1.0);
        x += 2.0;
    }
    let mut y = r.top();
    while y < r.bottom() {
        pixel(p, r.left(), y);
        pixel(p, r.right() - 1.0, y);
        y += 2.0;
    }
}

// ===== Widgets Windows 9x =====
fn bouton98(ui: &mut Ui, texte: &str, taille: Option<Vec2>) -> Response {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police.clone(), NOIR);
    let taille = taille.unwrap_or(galley.size() + vec2(28.0, 12.0));
    let (rect, reponse) = ui.allocate_exact_size(taille, Sense::click());
    let rect = net(rect);

    let enfonce = reponse.is_pointer_button_down_on();
    let survol = reponse.hovered() || reponse.has_focus();

    let p = ui.painter();
    p.rect_filled(rect, 0.0, GRIS);
    if enfonce {
        // enfoncé : blanc en bas/droite, noir en haut/gauche
        biseau(p, rect, NOIR, BLANC, FONCE, CLAIR);
    } else {
        // relevé : blanc en haut/gauche, noir en bas/droite
        biseau(p, rect, BLANC, NOIR, CLAIR, FONCE);
    }

    // quand on clique, le texte descend d'un pixel
    let decal = if enfonce { vec2(1.0, 1.0) } else { Vec2::ZERO };
    p.text((rect.center() + decal).round(), Align2::CENTER_CENTER, texte, police, NOIR);

    // pointillés à l'intérieur quand la souris touche le bouton
    if survol {
        pointille(p, rect.shrink(4.0).translate(decal));
    }
    reponse
}

fn champ98(ui: &mut Ui, texte: &mut String, largeur: f32, indice: &str) -> Response {
    let cadre = egui::Frame::none().fill(BLANC).inner_margin(4.0).show(ui, |ui| {
        ui.add(
            egui::TextEdit::singleline(texte)
                .frame(false)
                .desired_width(largeur)
                .hint_text(indice),
        )
    });
    creux98(ui.painter(), net(cadre.response.rect));
    cadre.inner
}

// Rectangle avec dégradé horizontal (gauche -> droite)
fn degrade_h(p: &Painter, r: Rect, gauche: Color32, droite: Color32) {
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    let mut m = Mesh::default();
    m.vertices.push(Vertex { pos: r.left_top(), uv: WHITE_UV, color: gauche });
    m.vertices.push(Vertex { pos: r.right_top(), uv: WHITE_UV, color: droite });
    m.vertices.push(Vertex { pos: r.right_bottom(), uv: WHITE_UV, color: droite });
    m.vertices.push(Vertex { pos: r.left_bottom(), uv: WHITE_UV, color: gauche });
    m.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(egui::Shape::mesh(m));
}

// Élément de barre de menu : 1re lettre soulignée, relief au survol,
// creux quand on clique
fn menu98(ui: &mut Ui, texte: &str) -> Response {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police.clone(), NOIR);
    let premiere = texte.chars().next().unwrap_or(' ').to_string();
    let larg_premiere = ui
        .painter()
        .layout_no_wrap(premiere, police, NOIR)
        .size()
        .x;

    let taille = galley.size() + vec2(14.0, 6.0);
    let (rect, reponse) = ui.allocate_exact_size(taille, Sense::click());
    let rect = net(rect);
    let enfonce = reponse.is_pointer_button_down_on();
    let survol = reponse.hovered();

    let p = ui.painter();
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    if enfonce {
        // creux : gris en haut/gauche, blanc en bas/droite
        trait_h(p, l, r, t, FONCE);
        trait_v(p, l, t, b, FONCE);
        trait_h(p, l, r, b - 1.0, BLANC);
        trait_v(p, r - 1.0, t, b, BLANC);
    } else if survol {
        // relief : blanc en haut/gauche, gris en bas/droite
        trait_h(p, l, r, t, BLANC);
        trait_v(p, l, t, b, BLANC);
        trait_h(p, l, r, b - 1.0, FONCE);
        trait_v(p, r - 1.0, t, b, FONCE);
    }

    let decal = if enfonce { vec2(1.0, 1.0) } else { Vec2::ZERO };
    let pos = (pos2(rect.left() + 7.0, rect.center().y - galley.size().y / 2.0) + decal).round();
    p.galley(pos, galley.clone(), NOIR);
    // souligne la 1re lettre (raccourci clavier, comme dans les vieux menus)
    let y = pos.y + galley.size().y - 2.0;
    trait_h(p, pos.x, pos.x + larg_premiere, y, NOIR);
    reponse
}

// ===== Thème global =====
fn style_win98(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    v.panel_fill = GRIS;
    v.window_fill = GRIS;
    v.extreme_bg_color = BLANC;
    v.override_text_color = Some(NOIR);
    v.selection.bg_fill = BLEU;
    v.selection.stroke = egui::Stroke::new(1.0, BLANC);
    v.window_rounding = egui::Rounding::ZERO;
    v.menu_rounding = egui::Rounding::ZERO;

    let w = &mut v.widgets;
    for etat in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        etat.rounding = egui::Rounding::ZERO;
        etat.expansion = 0.0; // plus de bouton qui "grossit" au survol
    }
    ctx.set_visuals(v);
}

// Ce que le thread d'écoute envoie à l'interface
enum Evenement {
    Message(String),
    Deconnecte,
}

struct App {
    ip: String,
    port: String,
    pseudo: String,
    erreur: String,
    saisie: String,
    messages: Vec<String>,
    flux: Option<TcpStream>,
    recepteur: Option<Receiver<Evenement>>,
}

impl Default for App {
    fn default() -> Self {
        App {
            ip: "127.0.0.1".to_string(),
            port: "5000".to_string(),
            pseudo: String::new(),
            erreur: String::new(),
            saisie: String::new(),
            messages: Vec::new(),
            flux: None,
            recepteur: None,
        }
    }
}

impl App {
    fn connecter(&mut self, ctx: &egui::Context) {
        self.erreur.clear();
        let ip_texte = self.ip.trim().to_string();
        let port_texte = self.port.trim().to_string();
        let pseudo = self.pseudo.trim().to_string();

        let ip: IpAddr = match ip_texte.parse() {
            Ok(ip) => ip,
            Err(_) => {
                self.erreur = format!("IP invalide : '{}' (exemple : 192.168.1.23)", ip_texte);
                return;
            }
        };
        let port: u16 = match port_texte.parse() {
            Ok(p) => p,
            Err(_) => {
                self.erreur = format!(
                    "Port invalide : '{}' (entier entre 0 et 65535 attendu)",
                    port_texte
                );
                return;
            }
        };
        if pseudo.is_empty() {
            self.erreur = "Le pseudo ne peut pas être vide".to_string();
            return;
        }

        let adresse = SocketAddr::new(ip, port);
        let mut flux = match TcpStream::connect_timeout(&adresse, Duration::from_secs(3)) {
            Ok(f) => f,
            Err(e) => {
                self.erreur = format!(
                    "Impossible de joindre {} : {}\nLe serveur est-il lancé ? L'IP et le port sont-ils corrects ?",
                    adresse, e
                );
                return;
            }
        };

        if writeln!(flux, "{}", pseudo).is_err() {
            self.erreur = "Connexion perdue pendant l'envoi du pseudo".to_string();
            return;
        }

        let lecture = BufReader::new(flux.try_clone().expect("Clonage impossible"));
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            for ligne in lecture.lines() {
                match ligne {
                    Ok(texte) => {
                        if tx.send(Evenement::Message(texte)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(Evenement::Deconnecte);
            ctx.request_repaint();
        });

        self.messages.clear();
        self.messages.push(format!("*** Connecté à {} ***", adresse));
        self.flux = Some(flux);
        self.recepteur = Some(rx);
    }

    fn deconnecter(&mut self) {
        if let Some(flux) = self.flux.take() {
            let _ = flux.shutdown(Shutdown::Both);
        }
        self.recepteur = None;
    }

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
            self.messages.push(format!("Moi : {}", texte));
            self.saisie.clear();
        } else {
            self.deconnecter();
            self.erreur = "Connexion perdue : impossible d'envoyer le message".to_string();
        }
    }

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

    fn ecran_chat(&mut self, ctx: &egui::Context) {
        let mut quitter = false;
        let mut envoi = false;

        egui::TopBottomPanel::top("haut").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Connecté en tant que {}", self.pseudo));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if bouton98(ui, "Se déconnecter", None).clicked() {
                        quitter = true;
                    }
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

        let cadre = egui::Frame::none().fill(GRIS).inner_margin(6.0);
        egui::CentralPanel::default().frame(cadre).show(ctx, |ui| {
            let zone = net(ui.max_rect());
            ui.painter().rect_filled(zone, 0.0, BLANC);
            creux98(ui.painter(), zone);
            ui.allocate_ui_at_rect(zone.shrink(4.0), |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for m in &self.messages {
                            let couleur = if m.starts_with("***") {
                                FONCE
                            } else if m.starts_with("Moi :") {
                                Color32::from_rgb(0, 0, 160)
                            } else {
                                NOIR
                            };
                            ui.label(egui::RichText::new(m).color(couleur));
                        }
                    });
            });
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
        let mut perdu = false;
        if let Some(rx) = &self.recepteur {
            while let Ok(evt) = rx.try_recv() {
                match evt {
                    Evenement::Message(t) => self.messages.push(t),
                    Evenement::Deconnecte => {
                        perdu = true;
                        break;
                    }
                }
            }
        }
        if perdu {
            self.deconnecter();
            self.erreur = "Connexion perdue : le serveur s'est arrêté.".to_string();
        }

        // 2. Barre de titre en dégradé (change quand la fenêtre perd le focus)
        let active = ctx.input(|i| i.focused);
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
                    .text(pos, Align2::LEFT_CENTER, "Messagerie interne", police.clone(), texte);
                ui.painter().text(
                    pos + vec2(1.0, 0.0),
                    Align2::LEFT_CENTER,
                    "Messagerie interne",
                    police,
                    texte,
                );
            });

        // 3. Barre de menus (pour l'instant : cliquer ne fait rien)
        egui::TopBottomPanel::top("menus")
            .frame(egui::Frame::none().fill(GRIS).inner_margin(egui::Margin::symmetric(2.0, 2.0)))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    if menu98(ui, "Fichier").clicked() {
                        // TODO : menu déroulant (Nouvelle connexion, Quitter...)
                    }
                    if menu98(ui, "Édition").clicked() {
                        // TODO : menu déroulant (Copier, Effacer l'historique...)
                    }
                    if menu98(ui, "Recherche").clicked() {
                        // TODO : rechercher dans les messages
                    }
                    if menu98(ui, "Aide").clicked() {
                        // TODO : à propos / aide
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

        // 4. Afficher le bon écran
        if self.flux.is_some() {
            self.ecran_chat(ctx);
        } else {
            self.ecran_connexion(ctx);
        }
    }
}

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
            Ok(Box::new(App::default()))
        }),
    )
}