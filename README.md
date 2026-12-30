<p align="center">
  <img src="screenshots/icon-512.png" alt="Chess++ icon" width="112" />
</p>

# Chess++

Serverless peer-to-peer online chess for the [Mudita Kompakt](https://mudita.com/products/kompakt/) (and any 64-bit ARM Android 11+ device, including E-Ink tablets), forked from [wanderwildwood's Chess+](https://github.com/wanderwildwood/MuditaOS-K-Chess-opensource) (itself built on [Mudita's open-source Chess](https://github.com/mudita/MuditaOS-K-Chess-opensource)).

## Screenshots

| Main Menu | Online P2P & Live Presence | Private Room Code | Live Timed Match |
| :---: | :---: | :---: | :---: |
| ![Main Menu](screenshots/1-main.png) | ![Online P2P Lobby](screenshots/2-online-lobby.png) | ![Private Room](screenshots/3-online-private.png) | ![Live Online Match](screenshots/4-online-game.png) |

## Download & Install

Grab the latest signed `arm64-v8a` APK from **[GitHub Releases](https://github.com/kongeskog/chess-plus-plus/releases/latest)** ([direct APK v2.0.0](https://github.com/kongeskog/chess-plus-plus/releases/download/v2.0.0/chessplusplus-2.0.0-arm64-v8a.apk)) and sideload it onto your Mudita Kompakt via Mudita Center or `adb install`.

- Installs cleanly **alongside** stock Mudita Chess and Chess+ under its own package ID (`com.kongeskog.chessplusplus`).
- Requires Android 11+ (`arm64-v8a`). Works over Wi-Fi and cellular (NAT hole punching + automatic Iroh relay fallback).

## What's New in Chess++

- **Serverless P2P Online Multiplayer powered by [Iroh](https://iroh.computer/)** — zero central matchmaking server, zero accounts, end-to-end encrypted QUIC:
  - **Quick Match (3+0 Blitz)**: a single unified Blitz pool so anyone tapping Quick Match pairs automatically worldwide using deterministic time-windowed Iroh rendezvous slots.
  - **Live Online & Searching Counter (`iroh-gossip`)**: see how many Chess++ players are currently online and searching right on the Online P2P screen and while matchmaking — completely serverless via a peer-to-peer gossip mesh.
  - **Private Rooms (6-character codes)**: create a private game with your choice of color (White, Black, or Random) and optional chess clock, and share a short, easy-to-read code (`BZ4-HRK`) over SMS, Signal, or voice.
  - **Direct Peer ID Join**: join by pasting either a 6-character room code or a player's persistent Iroh Endpoint ID.
  - **Live Online Match Controls**: real-time move sync with move highlighting, synchronized chess clocks, draw offers (Accept/Decline), 2-tap armed Resign, move history, and instant color-swapping Rematch over the same encrypted QUIC connection.
  - **E-Ink & Mudita Kompakt Ready**: built on Mudita Mindful Design (MMD), zero animations, high-contrast monochrome UI, R8-minified fast cold start (~0.65s), and a silent foreground keep-alive service so MediaTek DuraSpeed doesn't drop live matches.
- **Everything from Chess+**:
  - Play offline against the built-in Fairy-Stockfish 14 engine (12 levels from ~500 to ~2150 Elo).
  - Play 2-player local over-the-board games with an optional chess clock.

## Architecture

- **`iroh-chess/`**: Rust native P2P engine (`libchesspp_iroh.so`, `iroh = "1.7"`, `iroh-gossip = "0.103"`) implementing end-to-end encrypted QUIC connections (`ALPN: chesspp/p2p/1`), Pkarr/DNS discovery (`presets::N0`), Atlify-hosted dual-region relay fallback (`relay-us-west.atlify.com`, `relay-eu-central.atlify.com`) and UDP hole punching, deterministic room-code key derivation, serverless Quick Match slot probing/hosting, gossip-based online presence, and length-prefixed JSON wire framing over JNI.
- **`library/p2p/`**: Android JNI bridge, `OnlineMatchManager`, Crockford room code utilities, connectivity watcher, and silent foreground keep-alive service.
- **`features/online/`**: MMD E-Ink Online P2P lobby UI (Quick Match with live presence, Create Private Game, Join with Code, player name, Peer ID sharing).
- **`features/gameplay/`**: `RemoteParticipant` plugging directly into Chess+'s `Participant` / `Game` / `ChessBoard` loop alongside `PlayerParticipant` and `ComputerParticipant`.

## Building from Source

Requires JDK 17, Android SDK, Android NDK (for rebuilding the Rust Iroh library), and Rust with target `aarch64-linux-android`.

```sh
# 1. Run Rust P2P tests and cross-compile arm64-v8a libchesspp_iroh.so
cd iroh-chess
cargo test
./build-android.sh
cd ..

# 2. Run all Android/Kotlin unit tests and build the APK
./gradlew testDebugUnitTest
./gradlew :app-android:assembleRelease   # requires signing/ keystore
```

For signed release builds, place your keystore and `signing.properties` in `signing/` (gitignored) and run `./gradlew :app-android:assembleRelease`. For unsigned/debug-signed R8-minified local testing, run `./gradlew :app-android:assembleBenchmark`.

### Playing Against Pawn (0.94M Transformer) from Desktop

You can pair a desktop terminal running [d3xvn/pawn](https://github.com/d3xvn/pawn) (a 0.94M-parameter searchless chess transformer running locally on CPU via `uv` + pure NumPy) directly with Chess++ on your phone over the public Iroh network:

```sh
cd iroh-chess
./play-pawn.sh host                 # prints a 6-char room code to join on your phone
./play-pawn.sh join ABC-DEF         # join a private room hosted on your phone
./play-pawn.sh quickmatch           # pair via serverless 3+0 Blitz Quick Match
```

## License

GPL-3.0-only. See [LICENSE.md](LICENSE.md).

Chess++ bundles [Fairy-Stockfish](https://github.com/fairy-stockfish/Fairy-Stockfish) 14 (GPL-3.0+), [chesslib](https://github.com/bhlangonijr/chesslib) (Apache-2.0), [MMD](https://github.com/mudita/MMD) (Apache-2.0), and [Iroh](https://github.com/n0-computer/iroh) / [iroh-gossip](https://github.com/n0-computer/iroh-gossip) (Apache-2.0 / MIT). See **About → Licenses** inside the app for complete license notices and full texts.
