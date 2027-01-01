# Pruebas de ventanas

Usá Xvfb, xauth, xdotool, xclip, ImageMagick y dbus-run-session. La variante IBus también requiere ibus-daemon y setxkbmap. Desde la raíz del repo, después de compilar:

```sh
R=$(ui-tests/nest-up.sh)
B="${CARGO_TARGET_DIR:-$PWD/target}/release/wyss-console"
ui-tests/hosttest.sh "$R" "$B" "$R/capturas"
ui-tests/ctrlc.sh "$R" "$B" "$R/ctrlc.bin"
ui-tests/kbtest.sh "$R" "$B" "$R/teclado.bin" simple
ui-tests/kbspace.sh "$R" "$B" "$R/espacios.bin" ibus
ui-tests/uitest.sh "$R" "$B" "$R/capturas"
ui-tests/rstest.sh "$R" "$B" "$R/capturas"
ui-tests/seltest.sh "$R" "$B" "$R/capturas"
ui-tests/splittest.sh "$R" "$B" "$R/capturas"
ui-tests/hostlost.sh "$R" "$B" "$R/capturas"
ui-tests/searchtest.sh "$R" "$B" "$R/capturas"
ui-tests/launchtest.sh "$R" "$B" "$R/capturas"
ui-tests/launchmenutest.sh "$R" "$B" "$R/capturas"
ui-tests/tabstest.sh "$R" "$B" "$R/capturas"
ui-tests/slottest.sh "$R" "$B" "$R/capturas"
ui-tests/dragtest.sh "$R" "$B" "$R/capturas"
ui-tests/signaltest.sh "$R" "$B" "$R/capturas"
ui-tests/reporttest.sh "$R" "$B" "$R/capturas"
ui-tests/explorertest.sh "$R" "$B" "$R/capturas"
ui-tests/arsenaltest.sh "$R" "$B"
ui-tests/livetest.sh "$R" "$B"
ui-tests/arrivalstest.sh "$R" "$B" "$R/capturas"
ui-tests/settingstest.sh "$R" "$B" "$R/capturas"
ui-tests/updatetest.sh "$R" "$B" "$R/capturas"
ui-tests/nest-down.sh "$R"
```

Los scripts crean un HOME y un conjunto de directorios XDG por prueba. El caso de reconexión inicia el host hermano de la UI, verifica que la terminal sobrevive al cierre de la ventana y consulta el socket de esa prueba al reabrir. Los logs y capturas quedan en el directorio que imprime `nest-up.sh`.

Cada script termina con `exit 1` y un `FAIL ...` si lo que mide no se cumple. `common.sh` prueba con copias 755 de los binarios de `$B` (la UI no ejecuta un `wyss-host` escribible por el grupo, y `target/` sale 775). `hostlost.sh` mata el host y exige el aviso de la ventana; `searchtest.sh` exige el contador «1 of 1» (y «No matches» como control); `launchtest.sh` guarda y borra un lanzamiento desde Workspace y mira el disco; `launchmenutest.sh` baja con la rueda en un menú Launch que no entra en la ventana y abre el último, y abre otro desde el buscador; `tabstest.sh` abre 14 pestañas y exige que cada una quede a la vista; `slottest.sh` mata el shell con la ventana cerrada y exige que al reabrir se libere su lugar en el host; `dragtest.sh` arrastra pestañas y exige el orden nuevo, también al reabrir; `signaltest.sh` dispara los hooks de un agente falso y exige el signo de cada estado al comienzo de la pestaña, el aviso del escritorio (con un servicio falso, usa python-gobject) y el atajo Ctrl+Shift+A; `arsenaltest.sh` exige que volver a Arsenal no lo redibuje que una skill nueva en disco sí, que elegir otro grupo en la ficha quede guardado y que en «By use» se pueda sacar una skill y deshacer. `livetest.sh` exige que borrar una skill relea solo el lanzamiento abierto en Workspace. `arrivalstest.sh` instala skills con Workspace abierto y exige que «Select all» de la ventana «New skill» prenda y apague todos los lanzamientos, y que quede guardado. `reporttest.sh` abre el informe con un agente falso y exige que «Generate report» escriba el pedido sin enviarlo que un capítulo nuevo aparezca solo, que se marque al cambiar un archivo citado y que el PDF tenga su texto. `explorertest.sh` elige un archivo en el Explorador y exige que su ruta, unos renglones y dos marcados lleguen a la terminal sin Enter, y que un archivo nuevo aparezca solo. `settingstest.sh` recorre Ajustes con la lista y con la rueda, y exige que la sección marcada sea la que se ve y que cambiar una opción no mueva la página.
