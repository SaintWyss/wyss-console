# Runbook

Este crate Linux compila `wyss-console`, `wyss-host` y `wyss-screen`. El host solo atiende las operaciones que usa esta app. La aplicación lee las preferencias, los lanzamientos, el registro de sesiones y el layout guardados en los formatos admitidos.

- Compilar con `cargo build --release --offline --locked`. `remote/` es un crate aparte (`wyss-remote`, con red): compilarlo, probarlo y pasarle clippy desde su carpeta con el mismo `CARGO_TARGET_DIR`. La app Android está en `mobile/` y se arma con `mobile/build.sh`.
- Ejecutar `tools/test-isolated.sh`, `cargo clippy --offline --locked --all-targets -- -D warnings`, `python3 tools/gen-i18n.py --check` y `abi/check-abi.sh`.
- Windows se arma desde Linux con `tools/windows/package.sh`: ver [docs/WINDOWS.md](docs/WINDOWS.md). Lo propio de cada sistema va en `compat/os`; el resto del código no llama a Windows directo.
- Editar `i18n/es.json` y regenerar la tabla Rust con `python3 tools/gen-i18n.py`.
- No ejecutar pruebas contra el socket real, el display del usuario, su HOME, `~/.claude`, `~/.codex`, `~/.config/wyss-console` ni su llavero. Usar las rutas aisladas de [docs/TESTING.md](docs/TESTING.md). Guardar archivos temporales en `$HOME/.cache/wyss-build`.
- Usar datos sintéticos en el corpus de terminal y en los fixtures. Antes de publicar, revisar también archivos binarios de prueba y metadatos de capturas.
