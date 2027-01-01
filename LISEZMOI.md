# Prismeuh

Un launcher Minecraft Java natif (Rust + Slint). Licence GPL-3.0-only.
Projet indépendant : ni affilié à Prism Launcher, Mojang ou Microsoft, ni approuvé par eux.

- installe Minecraft, NeoForge, Forge, Fabric, Quilt et le bon Java
- crée des instances, installe des modpacks et des mods Modrinth avec leurs dépendances
- reprend telles quelles les instances d'un Prism Launcher existant

## Jouer

Sans connexion directe, Prismeuh prépare tout, ajoute l'instance au launcher Minecraft officiel et l'ouvre : il reste à cliquer sur Jouer.

La connexion directe demande un identifiant d'application Azure validé par Mojang :

1. sur https://portal.azure.com, « Inscriptions d'applications », « Nouvelle inscription », comptes Microsoft personnels uniquement
2. dans « Authentification », activer « Autoriser les flux clients publics »
3. envoyer l'identifiant (client) avec https://aka.ms/mce-reviewappid et attendre la réponse de Mojang
4. le coller dans Prismeuh, bouton « Compte »

## Où sont les fichiers

- `%APPDATA%\Prismeuh` : réglages, instances créées ici, session (chiffrée par Windows)
- `%LOCALAPPDATA%\Prismeuh` : Java, vignettes, journal des installeurs
- `%APPDATA%\.minecraft` : versions, bibliothèques, sons (format officiel) ; `launcher_profiles.json` est copié en `.avant-prisme` avant la première modification
- `%APPDATA%\PrismLauncher` : instances Prism existantes, lues et lancées sur place

## Migrer et importer

Bouton « Migrer » : copie les instances de Prism, CurseForge et Modrinth. Les originaux ne sont pas modifiés.
« Nouvelle instance », « Ouvrir un fichier » : .mrpack, zip CurseForge, export Prism.

Le catalogue CurseForge demande une clé API personnelle (formulaire « 3rd party » de CurseForge). Elle est chiffrée par Windows et ne part que vers api.curseforge.com.

## Pas pris en charge

Catalogue FTB, plusieurs comptes, skins, instances Prism avec jar mod ou composants modifiés à la main.

## Raccourcis

Flèches : changer d'instance. Entrée : jouer. Une lettre : chercher. Échap : fermer. F5 : relire.

## Compiler

    cargo build --release

Tests hors ligne : `tools/demo.py` fabrique de fausses instances, `tools/miroir.py` de faux serveurs (compiler avec `--features miroir`).

## Crédits

Format des instances : Prism Launcher et ses contributeurs (GPL-3.0). Interface : Slint (GPL-3.0).
Police : Bricolage Grotesque (OFL, voir `ui/fonts/OFL.txt`), renommée après découpe.
