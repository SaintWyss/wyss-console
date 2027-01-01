# Windows

Wyss Console corre en Windows 10 (1903 o posterior) y Windows 11 de 64 bits. Se arma desde Linux y se entrega como un solo archivo, `WyssConsole-<versión>-setup.exe`.

## Qué hace cada pieza

El código de Linux y el de Windows es el mismo. Lo que el sistema da distinto está en `compat/os`, el crate que en Linux reexporta `nix` y en Windows ofrece las mismas funciones.

| Pieza | En Windows |
| --- | --- |
| Terminales | ConPTY. El shell es PowerShell; la carpeta de la pestaña sigue a `cd`. |
| Host | `wyss-host.exe`, aparte de la ventana: las terminales siguen al cerrarla. |
| Sockets | AF_UNIX en `%LOCALAPPDATA%\wyss-console\run`, carpeta solo del usuario. Cada extremo comprueba el usuario del otro. |
| `wyss-screen` | Contenedor de aplicación sin permisos, un solo proceso, tope de memoria y sin llamadas de ventana. Windows exige registrar el contenedor (`WyssConsole.Screen`); lo hace el primer arranque y lo borra el desinstalador. El host le da al contenedor lectura sobre `wyss-screen.exe` y `ghostty-vt.dll`. |
| Permisos de archivos | Dueño y lista de acceso reales, traducidos a los bits que el resto del código compara. |
| Carpetas propias | Al arrancar, sus carpetas en `.config`, `.local/share`, `.local/state` y `%LOCALAPPDATA%` se cierran a otras cuentas. Hace falta: el aislamiento de Codex le da lectura del perfil entero a sus cuentas. |
| Cuentas ajenas | Usar Codex parado en la carpeta del usuario deja todo el perfil con escritura para sus cuentas. Las carpetas de paso se aceptan si solo escriben cuentas nombradas una por una; las del programa y las de datos tienen que ser solo del usuario, y se cierran al instalar y al arrancar. Límite: una cuenta con ese permiso puede cambiar por otra una carpeta de paso (`Programs`), o editar un archivo del usuario que le hayan abierto, y la app no lo nota. Vale para todo lo instalado ahí. |
| Credenciales | Misma bóveda; la llave de sellado va al Administrador de credenciales de Windows. |
| Avisos | Ícono junto al reloj con globo (`Shell_NotifyIcon`). Un clic lleva a la terminal. Con las notificaciones de Windows apagadas queda el ícono solo. |
| Una sola ventana | Socket `window.sock`; `wyss-console …` abre una pestaña en la que ya está. |
| Enlaces a carpetas | Uniones (junctions). Los secretos de los agentes nunca se copian ni se enlazan de otra forma. |
| Hooks de los agentes | Programa y argumentos, sin shell. La línea de uso pasa por PowerShell solo si la ruta tiene espacios o tildes. |
| `statusLine` propio | Se lee el uso y después corre el del dueño, con la misma entrada y en la shell que eligió Claude Code (Git Bash o PowerShell). |
| Actividad de Codex | El Administrador de reinicio de Windows dice qué conversación tiene abierta cada Codex. Mira las últimas 64. |
| Celulares | `wyss-remote.exe`, el mismo programa que en Linux. Habla con el host por su socket y cada extremo comprueba el usuario del otro. La clave y la lista quedan en `.local/state/wyss-console/remote`, cerrada a otras cuentas. El Firewall de Windows puede preguntar la primera vez. |
| Actualizar Wyss Console | El mismo botón de Ajustes, Acerca de. Descarga `WyssConsole-setup.exe`, comprueba su suma y lo corre con `--quiet`. Sin probar en una PC con Windows. |
| Actualizar sistema | `winget upgrade --all`. Se crea en instalaciones nuevas: una carpeta de lanzamientos que ya existe no se toca. |

## Qué no está

- La sugerencia para dividir las instrucciones de un proyecto: usa Landlock de Linux para que el CLI no pueda escribir.
- Seguir con las terminales abiertas después de cerrar la sesión: Windows termina todos los programas de la cuenta.
- Firma digital: SmartScreen avisa «editor desconocido» al abrir el instalador.

Las funciones de Git piden Git instalado.

## Armar

1. zig 0.17.0 y el destino de Rust `x86_64-pc-windows-gnullvm`.
2. GTK 4 de MSYS2: `mingw-w64-clang-x86_64-gtk4` y sus dependencias, descomprimidas en una carpeta (queda `clang64/` adentro).
3. `ghostty-vt.dll`, en el commit que fija `tools/build-ghostty-vt.sh`:

   ```sh
   zig build -Demit-lib-vt -Doptimize=ReleaseFast -Dtarget=x86_64-windows-gnu -Dcpu=baseline -Dstrip=true -Dversion-string=1.4.0 --prefix CARPETA
   ```

4. La app de los celulares, con `mobile/build.sh`, o su carpeta en `WYSS_APP`.
5. Con bash:

   ```sh
   export WYSS_ZIG=… WYSS_WIN_SYSROOT=… WYSS_WIN_GHOSTTY=CARPETA/bin/ghostty-vt.dll
   export WYSS_GHOSTTY_LICENSE=…/LICENSE   # del checkout de Ghostty
   source tools/windows/env.sh
   tools/windows/package.sh SALIDA
   ```

`SALIDA` queda con `bin/`, `share/`, `app/`, `licenses/` y el instalador. La primera vez, `tools/windows/setup` necesita `windows-sys` en la caché de Cargo, la misma versión que usa el resto.

## Instalar

Por usuario y sin administrador, en `%LOCALAPPDATA%\Programs\WyssConsole\<versión>-<huella>`. Windows no deja reemplazar un programa abierto, así que cada versión tiene su carpeta; la anterior se borra cuando nada de ella corre. Deja el acceso en Inicio y la entrada en Aplicaciones. Desinstalar cierra sus terminales y conserva ajustes y credenciales. `--quiet` no pregunta nada.

Si falta [Handy](https://github.com/cjpais/Handy) (licencia MIT), que pasa a texto los audios del celular, el instalador lo ofrece. Con un sí, descarga con `curl` de Windows la versión fijada en `tools/windows/setup/src/main.rs`, comprueba su suma SHA-256, la instala en silencio y lo abre para elegir el modelo de voz. Si algo de eso falla, Wyss Console queda instalada igual. `--quiet`, que es como se actualiza, no lo ofrece. Desinstalar Wyss Console no quita Handy. Sin probar en una PC con Windows.

## Probar

`cargo test --no-run --target x86_64-pc-windows-gnullvm` arma los ejecutables, que se copian a una PC con Windows con las bibliotecas de `bin/`, `wyss-screen.exe` y `wyss-host.exe` al lado. Para los casos que crean enlaces a archivos hace falta una consola de administrador o el modo de desarrollador. Los casos con guiones de shell, rutas POSIX o bits de permisos están marcados y corren solo en Linux.

Las pruebas de `remote/` se arman igual desde su carpeta, con `--release`: en debug iroh pasa el límite de símbolos de una DLL. Las que crean guiones de shell corren solo en Linux.
