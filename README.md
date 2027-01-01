# Prismeuh

A personal, non-commercial desktop launcher for Minecraft: Java Edition on Windows, written in Rust.

**NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.**

![Prismeuh home screen](screenshot.png)

## What it does

- Manages separate game instances, each with its own worlds, mods and settings
- Installs Minecraft, Java and the NeoForge, Forge, Fabric and Quilt mod loaders from their official servers
- Installs mods, modpacks, resource packs and shaders from Modrinth, and from CurseForge with an API key
- Imports existing instances from other launchers

## Account and privacy

- Players sign in with their own Microsoft account, on Microsoft's website (OAuth 2.0 device code flow). The app never sees the password.
- The app requests `XboxLive.signin` and `offline_access`, then uses the Minecraft services API to get a game token and the player's Java Edition profile.
- The refresh token is stored on the player's computer, encrypted with Windows DPAPI. It is only sent to Microsoft.
- There is no Prismeuh server, and no analytics.
- A Minecraft: Java Edition account is required. There is no offline or cracked mode.

Direct sign-in needs approval of the application ID by Mojang. Until then, Prismeuh starts the game through the official Minecraft Launcher.

## Publisher and contact

Prismeuh is made and published by Yoan Souben, who is solely responsible for it.
Contact: yoan@soubenfink.com

## License

GPL-3.0-only, see [LICENSE](LICENSE). The bundled font is Bricolage Grotesque (OFL, see `ui/fonts/OFL.txt`).
Prismeuh is an independent project, not affiliated with Prism Launcher. Documentation in French: [LISEZMOI.md](LISEZMOI.md).

Minecraft is a trademark of Mojang Synergies AB.
