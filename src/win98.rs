// win98.rs : la « boîte à outils » du style Windows 95/98, partagée par le client
// (client_gui.rs) et le serveur graphique (serveur_gui.rs).
//
// Pourquoi ce fichier ? La bibliothèque egui dessine par défaut des boutons modernes et
// arrondis. Windows 98, lui, utilisait des bords 3D de 1 pixel, tracés avec 4 couleurs.
// Ici on DESSINE donc tout à la main, pixel par pixel, avec des petits rectangles.
//
// Contenu, dans l'ordre :
//   1. la palette de couleurs
//   2. les briques de dessin (traits, bords 3D, pointillés)
//   3. les widgets : boutons, champs de saisie, menus, compteur, icônes
//   4. les barres de défilement
//   5. la fenêtre (boîte de dialogue) et la liste défilante
//   6. le thème global (style_win98)
//
// Comment lire le code : « Painter » = le pinceau qui dessine, « Rect » = un rectangle,
// « Ui » = la zone de l'interface où on place les widgets, « Response » = ce que l'utilisateur
// a fait sur un widget (survol, clic...). Les noms finissant par 98 sont à nous.
#![allow(dead_code)]

use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, Painter, Pos2, Rect, Response, Sense, Ui, Vec2};

// ===== Palette Windows 9x =====
// Les couleurs d'origine de Windows 95/98. Un bord 3D utilise 4 de ces couleurs :
//   - côté éclairé (haut et gauche)      : BLANC (extérieur) puis CLAIR (intérieur)
//   - côté dans l'ombre (bas et droite)  : NOIR (extérieur) puis FONCE (intérieur)
// GRIS est la couleur de fond des fenêtres et des boutons.
pub const GRIS: Color32 = Color32::from_rgb(192, 192, 192);
pub const CLAIR: Color32 = Color32::from_rgb(223, 223, 223);
pub const FONCE: Color32 = Color32::from_rgb(128, 128, 128);
pub const NOIR: Color32 = Color32::from_rgb(10, 10, 10);
pub const BLANC: Color32 = Color32::WHITE;
pub const GRIS_CLAIR: Color32 = Color32::from_rgb(208, 208, 208); // gris à peine plus clair
pub const BLEU: Color32 = Color32::from_rgb(0, 0, 128);
// Dégradés de la barre de titre (fenêtre active / inactive)
pub const TITRE_ACTIF_G: Color32 = Color32::from_rgb(0x00, 0x00, 0x80);
pub const TITRE_ACTIF_D: Color32 = Color32::from_rgb(0x10, 0x84, 0xD0);
pub const TITRE_INACTIF_G: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
pub const TITRE_INACTIF_D: Color32 = Color32::from_rgb(0xB5, 0xB5, 0xB5);

// ===== Briques de dessin "pixel" =====
/// Arrondit un rectangle aux pixels entiers de l'écran.
/// Sans ça, un trait de 1 pixel peut tomber « entre deux pixels » et sembler flou.
pub fn net(r: Rect) -> Rect {
    // arrondit aux pixels entiers pour avoir des traits nets
    Rect::from_min_max(r.min.round(), r.max.round())
}

/// Trait horizontal de 1 pixel d'épaisseur, de x0 à x1, à la hauteur y.
pub fn trait_h(p: &Painter, x0: f32, x1: f32, y: f32, c: Color32) {
    p.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + 1.0)), 0.0, c);
}

/// Trait vertical de 1 pixel d'épaisseur, à l'abscisse x, de y0 à y1.
pub fn trait_v(p: &Painter, x: f32, y0: f32, y1: f32, c: Color32) {
    p.rect_filled(Rect::from_min_max(pos2(x, y0), pos2(x + 1.0, y1)), 0.0, c);
}

/// Dessine un seul pixel noir en (x, y).
pub fn pixel(p: &Painter, x: f32, y: f32) {
    p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(1.0, 1.0)), 0.0, NOIR);
}

/// Dessine un DOUBLE contour 3D de 1 pixel (le « biseau » de Windows 98).
/// On donne 4 couleurs :
///   hg_ext / hg_int : contour extérieur / intérieur du côté haut + gauche
///   bd_ext / bd_int : contour extérieur / intérieur du côté bas + droite
/// Exemples : bouton relevé = (BLANC, NOIR, CLAIR, FONCE) ; bouton enfoncé = (NOIR, BLANC, FONCE, CLAIR).
/// La même fonction sert donc aux boutons, aux champs, aux menus : seules les couleurs changent.
pub fn biseau(p: &Painter, r: Rect, hg_ext: Color32, bd_ext: Color32, hg_int: Color32, bd_int: Color32) {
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

/// Cadre « creux » (comme gravé dans la fenêtre) : champs de saisie, zone de messages, listes.
pub fn creux98(p: &Painter, r: Rect) {
    biseau(p, r, FONCE, BLANC, NOIR, CLAIR);
}

/// Rectangle en pointillés (1 pixel sur 2). Windows l'affiche à l'intérieur d'un bouton
/// quand la souris le survole ou qu'il a le focus.
pub fn pointille(p: &Painter, r: Rect) {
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
/// Bouton Windows 98 normal (toujours cliquable). `taille = None` : la taille s'adapte au texte.
pub fn bouton98(ui: &mut Ui, texte: &str, taille: Option<Vec2>) -> Response {
    bouton98_etat(ui, texte, taille, true)
}

/// Bouton Windows 98. Si `actif` vaut false, il est grisé : fond plus sombre, pas de survol, pas de clic.
/// Renvoie une Response : on appelle ensuite `.clicked()` pour savoir si l'utilisateur a cliqué.
pub fn bouton98_etat(ui: &mut Ui, texte: &str, taille: Option<Vec2>, actif: bool) -> Response {
    // On mesure le texte (« galley ») pour pouvoir adapter la taille du bouton.
    let police = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police.clone(), NOIR);
    let taille = taille.unwrap_or(galley.size() + vec2(28.0, 12.0));
    // allocate_exact_size réserve la place du bouton dans la mise en page et renvoie sa Response.
    // Un bouton grisé n'écoute que le survol (Sense::hover) : il ne peut donc jamais être cliqué.
    let sens = if actif { Sense::click() } else { Sense::hover() };
    let (rect, reponse) = ui.allocate_exact_size(taille, sens);
    let rect = net(rect);

    // enfonce = bouton de la souris maintenu sur le bouton ; survol = souris dessus.
    let enfonce = reponse.is_pointer_button_down_on() && actif;
    let survol = (reponse.hovered() || reponse.has_focus()) && actif;

    let p = ui.painter();
    p.rect_filled(rect, 0.0, if actif { GRIS } else { Color32::from_rgb(160, 160, 160) });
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

/// Champ de saisie d'une ligne : fond blanc entouré d'un cadre creux.
/// `largeur` : largeur du texte ; `indice` : texte gris affiché quand le champ est vide.
pub fn champ98(ui: &mut Ui, texte: &mut String, largeur: f32, indice: &str) -> Response {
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

/// Rectangle avec un dégradé horizontal (couleur `gauche` vers couleur `droite`).
/// On construit un « Mesh » = deux triangles dont chaque coin a sa couleur ; la carte graphique
/// calcule toute seule le dégradé entre les coins. Sert à la barre de titre.
pub fn degrade_h(p: &Painter, r: Rect, gauche: Color32, droite: Color32) {
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    let mut m = Mesh::default();
    m.vertices.push(Vertex { pos: r.left_top(), uv: WHITE_UV, color: gauche });
    m.vertices.push(Vertex { pos: r.right_top(), uv: WHITE_UV, color: droite });
    m.vertices.push(Vertex { pos: r.right_bottom(), uv: WHITE_UV, color: droite });
    m.vertices.push(Vertex { pos: r.left_bottom(), uv: WHITE_UV, color: gauche });
    m.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(egui::Shape::mesh(m));
}

/// Un élément de barre de menus (« Fichier », « Édition »...). Pas de relief : le fond devient
/// gris foncé quand on clique ou tant que son menu déroulant est ouvert (`ouvert = true`).
/// La première lettre est soulignée, comme dans les vieux logiciels.
pub fn menu98(ui: &mut Ui, texte: &str, ouvert: bool) -> Response {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police.clone(), NOIR);
    let premiere = texte.chars().next().unwrap_or(' ').to_string();
    let larg_premiere = ui.painter().layout_no_wrap(premiere, police, NOIR).size().x;

    let taille = galley.size() + vec2(14.0, 6.0);
    let (rect, reponse) = ui.allocate_exact_size(taille, Sense::click());
    let rect = net(rect);

    let p = ui.painter();
    if reponse.is_pointer_button_down_on() || ouvert {
        p.rect_filled(rect, 0.0, Color32::from_rgb(160, 160, 160));
    }

    let pos = pos2(rect.left() + 7.0, rect.center().y - galley.size().y / 2.0).round();
    p.galley(pos, galley.clone(), NOIR);
    // souligne la 1re lettre (raccourci clavier, comme dans les vieux menus)
    let y = pos.y + galley.size().y - 2.0;
    trait_h(p, pos.x, pos.x + larg_premiere, y, NOIR);
    reponse
}

// ===== Menus déroulants =====
/// Largeur (en pixels) de tous les menus déroulants.
pub const LARGEUR_MENU: f32 = 240.0;

/// Petit signe devant une ligne de menu : rien, une coche (option activée) ou une puce (choix unique).
pub enum Marque {
    Aucune,
    Coche,
    Radio,
}

/// Dessine une coche pixel par pixel : 7 points de la forme du « V », chacun sur 2 pixels de haut pour qu'elle soit épaisse.
pub fn coche(p: &Painter, o: Pos2, c: Color32) {
    let points = [(0, 2), (1, 3), (2, 4), (3, 3), (4, 2), (5, 1), (6, 0)];
    for (dx, dy) in points {
        for k in 0..2 {
            p.rect_filled(
                Rect::from_min_size(pos2(o.x + dx as f32, o.y + (dy + k) as f32), vec2(1.0, 1.0)),
                0.0,
                c,
            );
        }
    }
}

/// Une ligne cliquable d'un menu déroulant. Au survol : fond bleu marine et texte blanc.
/// Si `active` vaut false, elle est grisée et ne réagit pas.
pub fn entree98(ui: &mut Ui, texte: &str, marque: Marque, active: bool) -> Response {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let sens = if active { Sense::click() } else { Sense::hover() };
    let (rect, reponse) = ui.allocate_exact_size(vec2(LARGEUR_MENU, 22.0), sens);
    let survol = active && reponse.hovered();

    let p = ui.painter();
    if survol {
        p.rect_filled(rect, 0.0, BLEU);
    }
    let couleur = if !active {
        FONCE
    } else if survol {
        BLANC
    } else {
        NOIR
    };
    let cx = rect.left() + 11.0;
    let cy = rect.center().y;
    match marque {
        Marque::Coche => coche(p, pos2(cx - 3.0, cy - 2.0).round(), couleur),
        Marque::Radio => {
            p.circle_filled(pos2(cx, cy).round(), 2.5, couleur);
        }
        Marque::Aucune => {}
    }
    p.text(
        pos2(rect.left() + 26.0, cy),
        Align2::LEFT_CENTER,
        texte,
        police,
        couleur,
    );
    reponse
}

/// Titre de catégorie dans un menu (texte gris, non cliquable).
pub fn categorie98(ui: &mut Ui, texte: &str) {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let (rect, _) = ui.allocate_exact_size(vec2(LARGEUR_MENU, 22.0), Sense::hover());
    ui.painter().text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        texte,
        police,
        FONCE,
    );
}

/// Trait de séparation entre deux groupes de lignes d'un menu : un trait gris foncé + un trait blanc dessous (effet gravé).
pub fn separateur98(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(LARGEUR_MENU, 6.0), Sense::hover());
    let y = (rect.center().y - 1.0).round();
    trait_h(ui.painter(), rect.left(), rect.right(), y, FONCE);
    trait_h(ui.painter(), rect.left(), rect.right(), y + 1.0, BLANC);
}

/// Icône « personne » de 16 x 16 pixels, dessinée avec des caractères :
/// '.' = transparent, K = noir, W = visage clair, w = ombre du visage, B / b = chemise bleue.
/// Pour la modifier, il suffit de changer les lettres.
pub const ICONE: [&str; 16] = [
    "................",
    ".....KKKKKKK....",
    "....KKKKKKKKK...",
    "...KKKKKKKKKKK..",
    "...KKKKWWWWWWK..",
    "...KKKWWWWWWWWK.",
    "...KKKWWKWWWWWWK",
    "...KKKWWWWWWWWK.",
    "...KKKWWWWWWwK..",
    "....KKWWWWWWK...",
    ".....KKWWWWK....",
    "......KKWWK.....",
    "...BBBBKKKKBBB..",
    "..BBBBBBBBBBBBB.",
    ".BBBBBBBBBBBBBB.",
    ".bbbbbbbbbbbbbb.",
];

/// Dessine une icône 16 x 16 à partir d'une grille de caractères (comme ICONE ci-dessus).
/// Chaque lettre correspond à une couleur (voir le `match`) ; chaque pixel est un petit rectangle de 1 x 1.
pub fn dessiner_icone(p: &Painter, o: Pos2, carte: &[&str; 16]) {
    for (y, ligne) in carte.iter().enumerate() {
        for (x, c) in ligne.chars().enumerate() {
            let couleur = match c {
                'K' => NOIR,
                'W' => Color32::from_rgb(220, 220, 220),
                'w' => Color32::from_rgb(160, 160, 165),
                'B' => Color32::from_rgb(0, 8, 180),
                'b' => Color32::from_rgb(0, 0, 110),
                'g' => GRIS,
                'D' => FONCE,
                'S' => Color32::from_rgb(0, 0, 170),
                'C' => Color32::from_rgb(0, 170, 170),
                _ => continue, // '.' = transparent
            };
            p.rect_filled(
                Rect::from_min_size(pos2(o.x + x as f32, o.y + y as f32), vec2(1.0, 1.0)),
                0.0,
                couleur,
            );
        }
    }
}

/// Raccourci : dessine l'icône « personne » à la position `o` (coin haut gauche).
pub fn icone_personne(p: &Painter, o: Pos2) {
    dessiner_icone(p, o, &ICONE);
}

/// Icône « ordinateur » (écran bleu sur un pied) pour la liste des serveurs, même principe que ICONE.
pub const ICONE_PC: [&str; 16] = [
    "................",
    ".KKKKKKKKKKKKKK.",
    ".KggggggggggggK.",
    ".KgDDDDDDDDDDgK.",
    ".KgDSSSSSSSSDgK.",
    ".KgDSCCSSSSSDgK.",
    ".KgDSSSSSSSSDgK.",
    ".KgDSSSSSSSSDgK.",
    ".KgDSSSSSSSSDgK.",
    ".KgDDDDDDDDDDgK.",
    ".KggggggggggggK.",
    ".KKKKKKKKKKKKKK.",
    "......KggggK....",
    "....KKKKKKKKKK..",
    "................",
    "................",
];

/// Texte dans un cadre creux au fond gris clair (non modifiable) : sert à afficher le pseudo.
/// Le cadre ne dépasse jamais `largeur_max` : si le texte est trop long, la taille de la police
/// diminue pour qu'il tienne ; en dernier recours il est coupé aux bords du cadre.
pub fn etiquette_creuse98(ui: &mut Ui, texte: &str, largeur_max: f32) -> Response {
    let marge = 18.0;
    let police = egui::TextStyle::Button.resolve(ui.style());
    let mut police_utilisee = police.clone();
    let mut galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police_utilisee.clone(), NOIR);

    if galley.size().x + marge > largeur_max {
        // on réduit la police proportionnellement (jamais sous 8 pixels)
        let ratio = ((largeur_max - marge) / galley.size().x).max(0.0);
        police_utilisee.size = (police.size * ratio).max(8.0);
        galley = ui
            .painter()
            .layout_no_wrap(texte.to_string(), police_utilisee.clone(), NOIR);
    }

    let largeur = (galley.size().x + marge).min(largeur_max);
    let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, 26.0), Sense::hover());
    let rect = net(rect);
    let p = ui.painter();
    p.rect_filled(rect, 0.0, GRIS_CLAIR);
    creux98(p, rect);
    // le texte est coupé aux bords du cadre : il ne peut jamais déborder
    p.with_clip_rect(rect.shrink(2.0)).text(
        pos2(rect.left() + 9.0, rect.center().y),
        Align2::LEFT_CENTER,
        texte,
        police_utilisee,
        NOIR,
    );
    reponse
}

/// Largeur du compteur de connectés : 6 (marge) + 16 (icône) + 6 + largeur du nombre + 8, au minimum 56.
/// Calculée à part pour que l'écran puisse réserver la place avant de dessiner le pseudo.
pub fn largeur_compteur(ui: &Ui, nombre: usize) -> f32 {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let w = ui
        .painter()
        .layout_no_wrap(nombre.to_string(), police, NOIR)
        .size()
        .x;
    (6.0 + 16.0 + 6.0 + w + 8.0).max(56.0)
}

/// Cadre creux à fond blanc affichant l'icône d'une personne suivie du nombre de connectés.
pub fn compteur98(ui: &mut Ui, nombre: usize) -> Response {
    let police = egui::TextStyle::Button.resolve(ui.style());
    let texte = nombre.to_string();
    let galley = ui
        .painter()
        .layout_no_wrap(texte.clone(), police.clone(), NOIR);
    let _ = &galley;
    let largeur = largeur_compteur(ui, nombre);
    let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, 26.0), Sense::hover());
    let rect = net(rect);
    let p = ui.painter();
    p.rect_filled(rect, 0.0, BLANC);
    creux98(p, rect);
    icone_personne(p, pos2(rect.left() + 6.0, (rect.center().y - 8.0).round()));
    p.text(
        pos2(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        texte,
        police,
        NOIR,
    );
    reponse
}

// ===== Barres de défilement Windows (d'après ton exemple) =====
/// Épaisseur d'une barre de défilement = côté d'un bouton fléché (15 pixels).
pub const LB: f32 = 15.0; // épaisseur d'une barre = taille d'un bouton fléché
/// Gris très foncé de l'ombre intérieure des boutons de barre (bas / droite).
pub const SOMBRE: Color32 = Color32::from_rgb(64, 64, 64); // ombre intérieure (bas / droite)

/// Direction d'une flèche de barre de défilement.
#[derive(Clone, Copy)]
pub enum Dir {
    Gauche,
    Droite,
    Haut,
    Bas,
}

/// Les 16 pixels (colonne, ligne) de la flèche « gauche », relevés sur un exemple de Windows 98
/// dans un bouton de 15 x 15. Les trois autres directions se déduisent par symétrie (voir fleche98).
pub const FLECHE: [(i32, i32); 16] = [
    (8, 4),
    (7, 5), (8, 5),
    (6, 6), (7, 6), (8, 6),
    (5, 7), (6, 7), (7, 7), (8, 7),
    (6, 8), (7, 8), (8, 8),
    (7, 9), (8, 9),
    (8, 10),
];

/// Dessine une flèche dans un bouton dont le coin haut gauche est `o`.
/// Symétries : Droite = miroir horizontal (15 - colonne) ; Haut / Bas = on échange colonne et ligne.
/// `decal` décale la flèche d'un pixel quand le bouton est enfoncé.
pub fn fleche98(p: &Painter, o: Pos2, dir: Dir, decal: Vec2, couleur: Color32) {
    for (c, r) in FLECHE {
        let (x, y) = match dir {
            Dir::Gauche => (c, r),
            Dir::Droite => (15 - c, r),
            Dir::Haut => (r, c),
            Dir::Bas => (r, 15 - c),
        };
        p.rect_filled(
            Rect::from_min_size(
                pos2(o.x + x as f32 + decal.x, o.y + y as f32 + decal.y),
                vec2(1.0, 1.0),
            ),
            0.0,
            couleur,
        );
    }
}

/// Fond de la piste d'une barre de défilement : un pixel blanc sur deux (damier) sur fond gris.
pub fn damier98(p: &Painter, r: Rect) {
    p.rect_filled(r, 0.0, GRIS);
    let mut m = egui::epaint::Mesh::default();
    for y in (r.top() as i32)..(r.bottom() as i32) {
        for x in (r.left() as i32)..(r.right() as i32) {
            if (x + y) % 2 == 0 {
                m.add_colored_rect(
                    Rect::from_min_size(pos2(x as f32, y as f32), vec2(1.0, 1.0)),
                    BLANC,
                );
            }
        }
    }
    p.add(egui::Shape::mesh(m));
}

/// Bouton fléché au bout d'une barre. Relevé : bord 3D + flèche. Enfoncé : simple contour gris foncé
/// et flèche décalée d'un pixel. `actif = false` : flèche grise (rien à défiler).
pub fn bouton_barre98(p: &Painter, r: Rect, enfonce: bool, dir: Dir, actif: bool) {
    p.rect_filled(r, 0.0, GRIS);
    let couleur = if actif { NOIR } else { FONCE };
    if enfonce {
        trait_h(p, r.left(), r.right(), r.top(), FONCE);
        trait_h(p, r.left(), r.right(), r.bottom() - 1.0, FONCE);
        trait_v(p, r.left(), r.top(), r.bottom(), FONCE);
        trait_v(p, r.right() - 1.0, r.top(), r.bottom(), FONCE);
        fleche98(p, r.min, dir, vec2(1.0, 1.0), couleur);
    } else {
        biseau(p, r, GRIS, NOIR, BLANC, SOMBRE);
        fleche98(p, r.min, dir, Vec2::ZERO, couleur);
    }
}

/// Une barre de défilement complète : flèche - piste en damier avec son « pouce » - flèche.
/// C'est NOTRE barre : egui ne permet pas de changer le style de la sienne, donc on cache celle
/// d'egui et on dessine la nôtre en gérant nous-mêmes la position de défilement.
///
/// Paramètres :
///   id_salt : un nom UNIQUE par barre (sinon egui confond deux barres : « Second use of widget ID »)
///   rect    : la zone occupée par la barre
///   vertical: true = barre verticale, false = horizontale
///   offset  : position de défilement actuelle, en pixels (MODIFIÉE par cette fonction)
///   max_off : défilement maximum possible (taille du contenu - taille visible)
///   contenu : taille totale du contenu ; vue : taille de la partie visible
pub fn barre98(
    ui: &mut Ui,
    id_salt: &str,
    rect: Rect,
    vertical: bool,
    offset: &mut f32,
    max_off: f32,
    contenu: f32,
    vue: f32,
) {
    let rect = net(rect);
    let longueur = if vertical { rect.height() } else { rect.width() };
    // La piste = la barre moins les deux boutons fléchés des extrémités.
    let long_piste = (longueur - 2.0 * LB).max(0.0);
    let carre = vec2(LB, LB);
    let (bout1, piste, bout2) = if vertical {
        (
            Rect::from_min_size(rect.min, carre),
            Rect::from_min_size(rect.min + vec2(0.0, LB), vec2(LB, long_piste)),
            Rect::from_min_size(pos2(rect.min.x, rect.max.y - LB), carre),
        )
    } else {
        (
            Rect::from_min_size(rect.min, carre),
            Rect::from_min_size(rect.min + vec2(LB, 0.0), vec2(long_piste, LB)),
            Rect::from_min_size(pos2(rect.max.x - LB, rect.min.y), carre),
        )
    };
    let (dir1, dir2) = if vertical {
        (Dir::Haut, Dir::Bas)
    } else {
        (Dir::Gauche, Dir::Droite)
    };
    // La barre n'est « active » que s'il y a vraiment quelque chose à défiler.
    let actif = max_off > 0.5 && contenu > 0.0;
    let id = egui::Id::new((id_salt, vertical));
    // dt = durée de l'image précédente (en secondes) : la vitesse de défilement ne dépend pas de la vitesse du PC.
    let dt = ui.input(|i| i.stable_dt);

    // position du pouce (la partie qu'on fait glisser) et sa course libre
    let mut pouce: Option<(Rect, f32)> = None;
    if actif && long_piste > 0.0 {
        // Taille du pouce proportionnelle à la part visible du contenu :
        // plus il y a de contenu caché, plus le pouce est petit. Jamais plus petit qu'un bouton.
        let long_pouce = (vue / contenu * long_piste).clamp(LB.min(long_piste), long_piste);
        let libre = long_piste - long_pouce;
        // Position du pouce : (avancement du défilement entre 0 et 1) x (course libre de la piste).
        let pos = (*offset / max_off).clamp(0.0, 1.0) * libre;
        let r = if vertical {
            Rect::from_min_size(piste.min + vec2(0.0, pos), vec2(LB, long_pouce))
        } else {
            Rect::from_min_size(piste.min + vec2(pos, 0.0), vec2(long_pouce, LB))
        };
        pouce = Some((net(r), libre));
    }

    // interactions
    let r1 = ui.interact(bout1, id.with("b1"), Sense::click());
    let r2 = ui.interact(bout2, id.with("b2"), Sense::click());
    if actif {
        // flèches : le défilement continue tant qu'on garde le bouton enfoncé
        if r1.is_pointer_button_down_on() {
            *offset -= 500.0 * dt;
            ui.ctx().request_repaint();
        }
        if r2.is_pointer_button_down_on() {
            *offset += 500.0 * dt;
            ui.ctx().request_repaint();
        }
        // clic dans la piste : on avance d'une "page"
        let rp = ui.interact(piste, id.with("piste"), Sense::click());
        if let (true, Some(pos), Some((po, _))) = (rp.clicked(), rp.interact_pointer_pos(), pouce) {
            let avant = if vertical { pos.y < po.min.y } else { pos.x < po.min.x };
            *offset += if avant { -vue * 0.9 } else { vue * 0.9 };
        }
        // glisser le pouce
        if let Some((po, libre)) = pouce {
            let rd = ui.interact(po, id.with("pouce"), Sense::drag());
            if rd.dragged() && libre > 0.0 {
                let d = if vertical { rd.drag_delta().y } else { rd.drag_delta().x };
                // On convertit le déplacement de la souris (en pixels de piste) en défilement du contenu.
                *offset += d * max_off / libre;
            }
        }
        // Sécurité : on ne défile jamais au-delà du début ni de la fin.
        *offset = offset.clamp(0.0, max_off);
    }

    // dessin
    let p = ui.painter();
    damier98(p, piste);
    bouton_barre98(p, bout1, actif && r1.is_pointer_button_down_on(), dir1, actif);
    bouton_barre98(p, bout2, actif && r2.is_pointer_button_down_on(), dir2, actif);
    if let Some((po, _)) = pouce {
        p.rect_filled(po, 0.0, GRIS);
        biseau(p, po, GRIS, NOIR, BLANC, SOMBRE);
    }
}

// ===== Fenêtre Windows 98 réutilisable =====
/// Bouton « X » (fermer) de la barre de titre : bord 3D 16 x 14 et une croix dessinée avec 4 pixels par ligne.
pub fn bouton_x98(p: &Painter, r: Rect, enfonce: bool) {
    p.rect_filled(r, 0.0, GRIS);
    if enfonce {
        biseau(p, r, NOIR, BLANC, FONCE, CLAIR);
    } else {
        biseau(p, r, BLANC, NOIR, CLAIR, FONCE);
    }
    let d = if enfonce { 1.0 } else { 0.0 };
    let ox = (r.center().x - 4.0).round() + d;
    let oy = (r.center().y - 3.5).round() + d;
    for i in 0..7i32 {
        for dx in [i, i + 1, 6 - i, 7 - i] {
            pixel(p, ox + dx as f32, oy + i as f32);
        }
    }
}

/// Boîte de dialogue Windows 98 : un voile invisible qui bloque les clics sur la fenêtre derrière
/// (comme une vraie boîte modale), puis la fenêtre avec sa barre de titre en dégradé et son bouton X.
///   id       : identifiant unique de la fenêtre
///   titre    : texte de la barre de titre
///   largeur  : largeur du contenu ; ancre / decalage : où la placer sur l'écran
///   contenu  : une fonction qui dessine l'intérieur (widgets, boutons...)
/// Renvoie true si l'utilisateur a cliqué sur la croix.
pub fn fenetre98(
    ctx: &egui::Context,
    id: &str,
    titre: &str,
    largeur: f32,
    ancre: Align2,
    decalage: Vec2,
    contenu: impl FnOnce(&mut Ui),
) -> bool {
    // Le voile : une zone transparente grande comme l'écran qui « avale » tous les clics.
    egui::Area::new(egui::Id::new((id, "voile")))
        .order(egui::Order::Middle)
        .fixed_pos(pos2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.allocate_response(ctx.screen_rect().size(), Sense::click_and_drag());
        });

    // La fenêtre elle-même, au premier plan (Order::Foreground).
    let mut fermer = false;
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Foreground)
        .anchor(ancre, decalage)
        .show(ctx, |ui| {
            let cadre = egui::Frame::none()
                .fill(GRIS)
                .inner_margin(egui::Margin::same(3.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    ui.set_width(largeur);

                    let (rect, _) = ui.allocate_exact_size(vec2(largeur, 20.0), Sense::hover());
                    degrade_h(ui.painter(), rect, TITRE_ACTIF_G, TITRE_ACTIF_D);
                    let police = egui::FontId::proportional(14.0);
                    let pos = pos2(rect.left() + 6.0, rect.center().y);
                    ui.painter()
                        .text(pos, Align2::LEFT_CENTER, titre, police.clone(), BLANC);
                    ui.painter()
                        .text(pos + vec2(1.0, 0.0), Align2::LEFT_CENTER, titre, police, BLANC);

                    // Bouton X en haut à droite de la barre de titre.
                    let bx = net(Rect::from_min_size(
                        pos2(rect.right() - 18.0, rect.top() + 3.0),
                        vec2(16.0, 14.0),
                    ));
                    let rx = ui.interact(bx, egui::Id::new((id, "x")), Sense::click());
                    bouton_x98(ui.painter(), bx, rx.is_pointer_button_down_on());
                    if rx.clicked() {
                        fermer = true;
                    }

                    // On appelle la fonction qui dessine l'intérieur de la fenêtre.
                    contenu(ui);
                });
            biseau(ui.painter(), net(cadre.response.rect), BLANC, NOIR, CLAIR, FONCE);
        });
    fermer
}

/// Zone blanche creuse avec notre barre de défilement verticale : elle contient une liste (arbre des serveurs, par ex.).
/// `offset` mémorise la position de défilement entre deux images ; `contenu` dessine les lignes.
pub fn liste_defilante98(ui: &mut Ui, zone: Rect, offset: &mut f32, contenu: impl FnOnce(&mut Ui)) {
    let zone = net(zone);
    ui.painter().rect_filled(zone, 0.0, BLANC);
    creux98(ui.painter(), zone);
    let interieur = zone.shrink(2.0);
    let vue = Rect::from_min_max(interieur.min, pos2(interieur.max.x - LB, interieur.max.y));
    let rect_v = Rect::from_min_max(pos2(interieur.max.x - LB, interieur.min.y), interieur.max);

    // On affiche la liste dans une ScrollArea d'egui dont la barre est CACHÉE (AlwaysHidden) :
    // elle gère le contenu et la molette, et c'est notre barre98 qui s'occupe de l'affichage et des clics.
    let defil = *offset;
    let sortie = ui
        .allocate_ui_at_rect(vue, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .drag_to_scroll(false)
                .scroll_offset(vec2(0.0, defil))
                .show(ui, |ui| contenu(ui))
        })
        .inner;

    // Taille du contenu et de la partie visible, pour régler le pouce de la barre.
    let contenu_h = sortie.content_size.y;
    let vue_h = sortie.inner_rect.height();
    let max_off = (contenu_h - vue_h).max(0.0);
    let mut off = sortie.state.offset.y.clamp(0.0, max_off);
    barre98(ui, "barre_serveurs", rect_v, true, &mut off, max_off, contenu_h, vue_h);
    if (off - sortie.state.offset.y).abs() > 0.5 {
        ui.ctx().request_repaint();
    }
    *offset = off;
}

// ===== L'arbre des serveurs : machines (IP) > salles (ports) =====
/// Hauteur (en pixels) d'une ligne des arbres de serveurs / salons.
pub const H_LIGNE: f32 = 22.0;

/// Un pixel de la couleur `c` en (x, y).
pub fn pixel_c(p: &Painter, x: f32, y: f32, c: Color32) {
    p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(1.0, 1.0)), 0.0, c);
}

/// Trait vertical pointillé (un pixel sur deux) : les liaisons de l'arbre.
/// On teste `y % 2` sur la position réelle pour que deux traits voisins restent alignés.
pub fn pointille_v(p: &Painter, x: f32, y0: f32, y1: f32, c: Color32) {
    let mut y = y0.ceil();
    while y < y1 {
        if (y as i32) % 2 == 0 {
            pixel_c(p, x, y, c);
        }
        y += 1.0;
    }
}

/// Trait horizontal pointillé, même principe que pointille_v.
pub fn pointille_h(p: &Painter, x0: f32, x1: f32, y: f32, c: Color32) {
    let mut x = x0.ceil();
    while x < x1 {
        if (x as i32) % 2 == 0 {
            pixel_c(p, x, y, c);
        }
        x += 1.0;
    }
}

// ===== Thème global =====
/// Thème global : à appeler UNE fois au démarrage. Part du thème clair d'egui, puis remplace les couleurs
/// (fond gris, texte noir, sélection bleu marine) et supprime tous les arrondis. `expansion = 0`
/// empêche les boutons de grossir quand on les survole ; les barres de défilement natives sont « pleines ».
pub fn style_win98(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    v.panel_fill = GRIS;
    v.window_fill = GRIS;
    v.extreme_bg_color = BLANC;
    v.override_text_color = Some(NOIR);
    v.selection.bg_fill = BLEU;
    v.selection.stroke = egui::Stroke::new(1.0_f32, BLANC);
    v.window_rounding = egui::Rounding::ZERO;
    v.menu_rounding = egui::Rounding::ZERO;

    let w = &mut v.widgets;
    for etat in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        etat.rounding = egui::Rounding::ZERO;
        etat.expansion = 0.0; // plus de bouton qui "grossit" au survol
    }
    ctx.set_visuals(v);
    ctx.style_mut(|st| {
        st.spacing.scroll = egui::style::ScrollStyle::solid();
    });
}