# Privacy

Chess++ is built for privacy-first offline and peer-to-peer online chess, with no accounts, no ads, no analytics, and no central game server.

## Offline Modes

When playing against the computer (Fairy-Stockfish 14) or 2-player local mode, Chess++ does not open any network connections. Your saved game, options, and statistics stay strictly in the app's private storage on your phone.

## Online P2P Multiplayer (Iroh)

When you open **Play Online** and start Quick Match, Create Private Game, or Join with Code:

- Chess++ uses [Iroh](https://iroh.computer/) end-to-end encrypted QUIC peer-to-peer connections.
- Iroh uses number 0's public discovery (`dns.iroh.link`) to resolve endpoint public keys and Atlify-hosted relay servers (`relay-us-west.atlify.com`, `relay-eu-central.atlify.com`) to assist with NAT traversal or encrypted relay fallback. Relays cannot read game messages or player names; traffic is end-to-end encrypted with TLS 1.3 between the two players' endpoints.
- Your chosen display name, room code, chess moves, draw/resign/rematch signals, and clock values are exchanged only with the opponent you match with.
- A persistent Ed25519 keypair (`iroh_node.key`) is generated locally and stored only in the app's private files directory. Uninstalling the app or clearing app data deletes it permanently.

## Permissions

- `INTERNET` and `ACCESS_NETWORK_STATE`: used only for Online P2P multiplayer via Iroh.
- `FOREGROUND_SERVICE`: used only during an active online matchmaking/game session to keep the peer-to-peer connection alive if the screen briefly sleeps.

## Attribution

Chess++ is a fork of [wanderwildwood's Chess+](https://github.com/wanderwildwood/MuditaOS-K-Chess-opensource), built on [Mudita's open-source Chess](https://github.com/mudita/MuditaOS-K-Chess-opensource).
