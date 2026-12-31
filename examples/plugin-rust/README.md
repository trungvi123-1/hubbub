# A plugin in Rust

Tic-tac-toe against a computer that never loses. All of it is in [`src/lib.rs`](src/lib.rs): a command, a card with a board, the state that travels with the card, and texts in two languages.

```sh
cargo build --release --target wasm32-unknown-unknown -p tic-tac-toe
```

Then open **Plugins** in Hubbub, press **Upload .wasm file** and pick `target/wasm32-unknown-unknown/release/tic_tac_toe.wasm`.

The game rules are ordinary Rust, so they are tested like any other code: `cargo test -p tic-tac-toe`.

What plugins can do and where the limits are is described in [`docs/plugins.md`](../../docs/plugins.md).
