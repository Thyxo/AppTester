# AppTester

Windows-app i Rust, der spejler og styrer en iPhone, og en MCP-server, så Claude kan teste ejerens iPhone-apps. Ingen app på telefonen, ingen USB, ingen administrator. Al tekst i appen er dansk, kort og uden udviklerord.

## Byg og test

- `cargo test` · `cargo clippy --release` · `scripts/byg.ps1` samler `dist\AppTester` (luk appen først).
- `AppTester.exe prøve` = uden Bluetooth; hver rapport skrives i `%LOCALAPPDATA%\AppTester\log.txt`.
- Push ikke, før ejeren har testet og sagt til.

## Arkitektur

- `main.rs` starter det hele. `AppTester.exe mcp` er kun en bro fra stdin/stdout til det åbne vindue (`mcp.rs`, named pipe).
- Billede: `airplay.rs` (UxPlay.exe) → RTP → `h264.rs` → `video.rs` (Media Foundation, D3D11) → `gfx.rs`/`ui.rs` (Direct2D).
- Lyd: UxPlay → RTP L16 → `audio.rs` (WASAPI).
- Styring: `ui.rs` og `tools.rs` → `input.rs` (én tråd med al timing) → `ble.rs` (Bluetooth HID) med rapporterne i `hid.rs` og tasterne i `keys.rs`.
- `ocr.rs` finder tekst på skærmen med Windows' egen OCR.

## Nemme at ødelægge

- **HID-kortet i `hid.rs`:** iOS husker det pr. parring. Ændres det, eller slås Bluetooth-tastaturet til/fra, skal telefonen glemme pc'en og parres igen.
- **Touch kræver Zoom** i Tilgængelighed. Koordinater er altid i telefonens højformat (0–10000), også når den ligger ned.
- **Slip altid:** alt, der trykker ned, skal også slippe ved fejl, fokustab og Stop. Ellers hænger en finger eller tast på telefonen.
- **Brugeren vinder:** rører ejeren selv telefonen i vinduet, afbrydes Claude.
- **AltGr** kommer fra Windows som falsk Ctrl + Alt; se `altgr_follows` i `ui.rs`.
- **C-biblioteket er bygget ind** (`.cargo/config.toml`), så exe-filen ikke kræver ekstra DLL-filer.
- Ikonet er færdigt; lav det ikke om uden at spørge.
- **`INSTRUCTIONS` i `mcp.rs`** er opskriften, alle Claude-samtaler får, også på opdatering gennem SideStore. SideStore selv må aldrig opdateres uden at spørge (særlig udgave med ur).
