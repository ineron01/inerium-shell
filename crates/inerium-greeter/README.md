# inerium-greeter

Native Rust/GTK4 login screen greeter for `greetd` and `cage` Wayland kiosk.

## Installation
- Binary: `/usr/bin/inerium-greeter`
- Config: `/etc/greetd/config.toml`
- Enable: `sudo inerium greeter enable`

## Build
```bash
cargo build --release -p inerium-greeter -j 4
```
