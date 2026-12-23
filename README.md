# AppTester

Se og styr din iPhone fra Windows, og lad Claude teste dine apps. Der skal ikke installeres noget på telefonen.

- **Skærm og lyd** kommer over wifi med AirPlay (Skærmspejling).
- **Tryk, stryg og tastatur** går over Bluetooth, som om pc'en var en touchskærm og et tastatur.
- **Claude** får 13 værktøjer: se skærmen, læse tekst, trykke, stryge, skrive, åbne apps og vente på noget.

## Kom i gang

1. Åbn `dist\AppTester\AppTester.exe`. Spørger Windows om netværk, så tillad det.
2. iPhone: Kontrolcenter → Skærmspejling → **AppTester**.
3. iPhone: Indstillinger → Bluetooth → vælg pc'en og **Par**. Windows viser en besked nederst til højre: klik på den, og vælg Tillad inden 30 sekunder.
4. iPhone: Indstillinger → Tilgængelighed → **Zoom** til. Uden den ignorerer iOS trykkene.

Har pc'en før været parret med et lignende program (AirMirror, iMirror), så vælg **Glem denne enhed** på iPhonen først. Kun ét af programmerne kan være åbent ad gangen.

| På pc'en | På iPhonen |
|---|---|
| Klik / træk / hjul | Tryk / stryg / rul |
| Ctrl + træk | Zoom med to fingre |
| Højreklik | Hjem |
| Ctrl + C, V, A, Z … | ⌘ + samme tast |
| Ctrl + Shift + V | Skriver pc'ens udklipsholder |

Driller touch, så vælg **Mus** i panelet, og slå AssistiveTouch til på iPhonen.

## Claude

Tryk **Kopiér opsætning til Claude** i appen, kør linjen i en terminal, og genstart Claude. Skriv fx: *"Åbn SecretKeys, og test at tastaturet kan skrive æøå"*. Claude kan også selv hente en ny version af appen i SideStore, før den tester. Du kan altid trykke **Stop**, og rører du selv telefonen i appen, holder Claude inde.

## Byg

Kræver Rust og Visual Studio C++ Build Tools.

    powershell -ExecutionPolicy Bypass -File scripts\byg.ps1

`AirPlay`-mappen (UxPlay og GStreamer) bygges i [iphone-mirror-windows](https://github.com/phh235/iphone-mirror-windows) og kopieres ind af scriptet. `AppTester.exe prøve` åbner appen uden Bluetooth: styringen skrives kun i loggen.

## Licens

GPL-3.0-or-later, fordi appen bruger kode fra iMirror og hjælperen UxPlay. Bluetooth-touch bygger på IceScreen Touch (MIT). Se `licenses`.
