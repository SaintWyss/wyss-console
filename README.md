<div align="center">

<h1><img src="docs/portada/portada.png" alt="Wyss Console. Tus terminales siguen vivas aunque cierres la ventana."></h1>

<a href="https://github.com/SaintWyss/wyss-console/releases/latest/download/wyss-console-linux-x86_64.tar.gz"><img src="docs/portada/linux.png" width="32%" alt="Descargar para Linux"></a>
<a href="https://github.com/SaintWyss/wyss-console/releases/latest/download/WyssConsole-setup.exe"><img src="docs/portada/windows.png" width="32%" alt="Descargar para Windows"></a>
<a href="https://github.com/SaintWyss/wyss-console/releases/latest/download/wyss-console-android.apk"><img src="docs/portada/android.png" width="32%" alt="Descargar para Android"></a>

</div>

## Cerrás la ventana, el trabajo sigue

<div align="center">
<img src="docs/portada/terminales-vivas.gif" width="100%" alt="Una terminal cuenta segundos, la ventana se cierra en el 7 y al reabrirla la cuenta va por el 12.">
</div>

## Te avisa cuando termina

Cada pestaña muestra en qué anda su agente: gira mientras trabaja, **!** verde cuando terminó y **!** amarillo cuando te necesita. Si estás en otra cosa, te llega un aviso del sistema. **Ctrl+Shift+A** te lleva a la que espera.

<div align="center">
<img src="docs/portada/senales.gif" width="100%" alt="Tres pestañas con agentes trabajando. Una termina y muestra un signo verde, otra pregunta algo y muestra uno amarillo; cada una manda su aviso.">
</div>

## Arsenal: todas tus skills, ordenadas

Cada skill con su grupo y su ficha: qué hace, dónde está instalada y cómo se pide. En **Por tarea** ves qué herramienta sirve para cada cosa y, si hay varias, elegís cuál usa el agente. Cuando instalás una skill propia, Claude Code escribe su ficha. Y en **Por uso**, nuevo en la 0.5.0, ves cuáles hace más de 30 días que no usás y las sacás de ahí; **Deshacer** las devuelve.

<div align="center">
<img src="docs/portada/arsenal.gif" width="100%" alt="Se abre un grupo de skills, la ficha de una, la tabla por tarea, donde se elige qué herramienta usar, y Por uso, de donde se sacan dos que no se usan.">
</div>

## Un preset para cada trabajo

Uno para diseñar, otro para escribir, otro para revisar seguridad. Cada uno arranca con sus skills, sus MCP, sus hooks y sus permisos, y muestra cuánto contexto ocupa antes de empezar. Lo armás una vez en **Workspace** y lo abrís desde **Lanzar**.

<div align="center">
<img src="docs/portada/presets.gif" width="100%" alt="En el preset Diseñar pantallas se apagan los grupos que no hacen falta: pasa de 22 skills a 14.">
</div>

## Todo a la vista

Dividí la pantalla con **Ctrl+Shift+D** o **Ctrl+Shift+E** y corré una cosa en cada panel.

<div align="center">
<img src="docs/portada/dividir.gif" width="100%" alt="La ventana se divide en tres paneles: historial de cambios, código y pruebas.">
</div>

## Tu proyecto en un mapa

En el **Explorador** cada parte del proyecto es una caja: la abrís y ves sus archivos, qué usa y quién la usa. En amarillo, lo que cambió; en verde, lo nuevo. Lo arma leyendo el código, sin gastar en agentes.

<div align="center">
<img src="docs/portada/explorador.gif" width="100%" alt="El mapa de un proyecto. Se abre una caja con sus archivos y después se marca otra con todo lo que se conecta con ella.">
</div>

## Encontralo al toque

**Ctrl+Shift+F** busca en el historial de la terminal y salta de un resultado a otro.

<div align="center">
<img src="docs/portada/buscar.gif" width="100%" alt="Se busca una palabra en el historial y se salta de un resultado al anterior.">
</div>

## Claude Code y Codex, a un clic

Guardá cómo arranca cada agente, en qué carpeta y con qué permisos. Después lo abrís desde **Lanzar**. Cada agente se instala aparte.

<div align="center">
<img src="docs/portada/agentes.png" width="100%" alt="El menú Lanzar abierto, con Claude Code y Codex.">
</div>

## Seguilo desde el celular

La misma terminal en tu Android: ves qué agente terminó, cuál trabaja y cuál te espera, y le contestás desde ahí.

Nuevo en la 0.5.0:

- **Fotos y archivos.** Sacá una foto, elegila de la galería o mandá un archivo, y el agente lo recibe con tu mensaje. Hasta cinco cosas y 20 MB por vez.
- **Audio.** Hablá y tu PC lo pasa a texto con [Handy](https://github.com/cjpais/Handy), sin mandarlo a internet. Lo leés y lo enviás vos.
- **Responder desde el aviso.** Cuando un agente te espera, tocá **Responder** y elegí una de sus opciones.
- **Copiar.** Lo que copia un programa, como `/copy` de Claude Code, queda en el portapapeles del celular.

<div align="center">
<img src="docs/portada/celular.png" width="100%" alt="La ventana de la PC y dos pantallas del celular: la lista de terminales con el estado de cada agente, y una terminal con una foto y un archivo listos para mandar.">
</div>

## Con tus colores

Once temas para elegir en Ajustes.

<div align="center">
<img src="docs/portada/temas.png" width="100%" alt="Una misma ventana cortada en franjas, cada una con un tema distinto.">
</div>

## Instalar

**Linux.** Ubuntu 24.04, Debian 13, Fedora 40 o posteriores, de 64 bits. Hace falta GTK 4.14 o posterior (`sudo apt install libgtk-4-1` en Ubuntu y Debian). Se instala solo para tu usuario:

```sh
tar xzf wyss-console-linux-x86_64.tar.gz
cd wyss-console-*-linux-x86_64
./install.sh install
```

Queda en el menú como **Wyss Console**. `./install.sh uninstall` la quita.

**Windows (de prueba).** Tiene las funciones de la de Linux. Lo que se sumó desde la 0.3.0, como el acceso desde el celular, Handy y el botón para actualizar, todavía no se probó en una PC con Windows, y falta una revisión de seguridad externa. Abrí `WyssConsole-setup.exe`. No pide administrador. El programa no tiene firma digital, así que Windows avisa «editor desconocido»: **Más información → Ejecutar de todas formas**. Queda en Inicio y se quita desde Aplicaciones. Desde la 0.5.0 ofrece instalar [Handy](https://github.com/cjpais/Handy), que pasa a texto los audios del celular. [Qué cambia en Windows](docs/WINDOWS.md).

**Android.** Android 8 o posterior, de 64 bits (ARM). Abrí el archivo en el celular y permití instalar aplicaciones de ese origen. La app maneja las terminales de tu PC, con Linux o con Windows: se vincula desde Ajustes → Celulares. La PC y el celular tienen que tener la misma versión. Para mandar audios, la PC necesita [Handy](https://github.com/cjpais/Handy) con un modelo de voz elegido; en Windows lo ofrece el instalador.

**Actualizar.** En la PC, **Ajustes → Acerca de → Buscar actualizaciones**: si hay una versión nueva, el mismo botón la descarga, comprueba que llegó entera y la instala. Los celulares vinculados reciben la app desde la PC. Las versiones 0.2.0 y 0.3.0 no tienen ese botón: la siguiente se instala a mano, encima.

`SHA256SUMS`, en la [página de versiones](https://github.com/SaintWyss/wyss-console/releases), sirve para comprobar las descargas.

## Qué es

Consola abre terminales en pestañas y paneles. Workspace organiza proyectos y lanzamientos. Personalización reúne Distribuidores, Arsenal y Credenciales. Ajustes guarda las preferencias de la aplicación.

## Pantallas

| Pantalla | Qué hace |
| --- | --- |
| Consola | Terminales en pestañas y paneles divididos, con búsqueda en el historial. El host las mantiene vivas al cerrar la ventana y la Consola se vuelve a enganchar al abrirla. |
| Workspace | Lista los lanzamientos de Sistema (comandos por distribución, como Actualizar sistema) y de Agentes. El editor tiene General, Instrucciones, Skills, Plugins, MCP, Hooks y Resumen, y guarda en `~/.config/wyss-console/launch/*.toml`. Si un lanzamiento que ejecuta algo (comandos, `before` o acceso total) cambió fuera del editor, al abrirlo muestra la carpeta y los comandos exactos y pide aprobación. Claude Global y Codex Global (`claude-global.toml`, `codex-global.toml`) son fijos: Workspace los muestra y los abre, pero no los edita ni los borra. |
| Explorador | El proyecto de la terminal en uso como un mapa: cada funcionalidad es una caja que se abre en sus archivos, con lo que cambió desde la fecha que elijas. Sale de leer el código, sin agentes. |
| Personalización → Distribuidores | Las carpetas donde cada proveedor lee sus instrucciones y skills. |
| Personalización → Arsenal | La biblioteca lista skills por grupo y, aparte, hooks, servidores MCP y agentes; cada entrada abre su ficha técnica (`arsenal-sheets.json` en español y `arsenal-sheets-en.json` en inglés, escritas por un agente, solo se muestran; en inglés, una entrada sin ficha propia muestra la española). **Modelo** filtra por Claude Code o Codex. El botón **Arsenal** muestra los casos de uso (`arsenal-cases.json`) con las skills que cubren cada uno, su comando y su entrega; donde varias se superponen elegís cuál usar (`arsenal-choices.json`) y cada lanzamiento nuevo le pasa esas elecciones al agente (Claude Code por `--append-system-prompt-file`, Codex por `-c developer_instructions` salvo que su configuración ya lo defina). Un agente tipeado a mano en una terminal no las recibe. **Por uso** dice cuándo usó cada skill tuya Claude Code (`~/.claude.json`) y Codex (la última sesión que nombró su `SKILL.md` en un comando), por categoría o por fecha; en amarillo, las que ninguno usó en más de 30 días. Las que marques se sacan de `~/.claude/skills`, `~/.agents/skills` y `~/.codex/skills`: van enteras a `removed-skills/` en la carpeta de Arsenal y **Deshacer** devuelve las últimas que sacaste, mientras la aplicación siga abierta. La copia de la biblioteca queda. Las de un plugin no aparecen. Una skill propia recién instalada entra sola mientras la aplicación está abierta: se copia a la biblioteca y Claude Code, sin herramientas y con el texto de la skill como dato, escribe una vez su grupo, sus casos de uso y su ficha en los dos idiomas; lo ya escrito y tus elecciones no se tocan. Hace hasta 10 por sesión; si una falla o sobra, Arsenal la nombra y ofrece escribirla. Las de un plugin no entran solas. `WYSS_ARSENAL_ENROLL=off` lo apaga. Sin ficha ni grupo, el orden de `arsenal-order.json` agrupa; el botón de ordenamiento puede generarlo con Claude Code sin herramientas habilitadas. Qué carga cada lanzamiento se elige en Workspace. Se sincroniza con tus otras PC por una carpeta de Syncthing; lo que llega de otra PC se aplica solo. El estado de la sincronización está en Ajustes → Synchronization. |
| Personalización → Credenciales | Claves por proveedor. La clave se pide en un diálogo propio y nunca se muestra; la lista enseña nombre y huella. Borrar pide escribir el nombre. |
| Ajustes | Apariencia, idioma, pantalla de inicio, terminal (fuente, historial, cursor), qué pasa con las terminales al cerrar la ventana, Acerca de y Restablecer. |

En los lanzamientos de Codex, la pestaña **MCP** permite elegir qué servidores del `config.toml` se usan al arrancar. **Skills** muestra el catálogo vigente de Personalización → Arsenal para el agente elegido. Cada skill con una fuente habilitada aparece una vez. Las fuentes desactivadas en la configuración del proveedor o en un plugin quedan fuera del listado y del contador. Las skills visibles que Workspace no puede ajustar se muestran como solo lectura. **Skills → Entorno → Cuenta de Codex** incluye las skills del catálogo instaladas en `$CODEX_HOME/skills` o `~/.codex/skills`. Workspace guarda los ajustes de skills y MCP con el lanzamiento. **Ediciones** usa `workspace-write` con aprobación `on-request`.

El host consulta la ayuda del ejecutable instalado de Codex o Claude Code. Si falta una opción del lanzamiento, la Consola avisa qué se omitió. **Acceso total** aparece cuando la ayuda anuncia su parámetro y conserva las comprobaciones de aprobación.

## Sincronización entre tus PC

Mientras haya una ventana abierta, cada 15 segundos la Consola publica sus cambios y **aplica solos** los que llegan, sin pedir confirmación: la carpeta de Syncthing es solo entre tus propias PC. Viajan las skills y demás capacidades de la biblioteca, presets y selecciones, y estos archivos de `wyss-console/arsenal`: `arsenal-sheets.json`, `arsenal-sheets-en.json`, `arsenal-order.json`, `arsenal-cases.json`, `arsenal-choices.json`, `arsenal-themes.json`, `environment.json`, `environment-codex.json`, `project-instructions.json`, `role-instructions.json`, `roles.json` y `groups.json`. Los lanzamientos y las preferencias (`~/.config/wyss-console`) viajan directo por Syncthing. Quedan en cada PC las aprobaciones de lanzamientos, el layout, las credenciales y la base SQLite.

Lo que no pasa la validación o trae una credencial se rechaza. Cada archivo viaja entero: si se cambia en las dos PC antes de verse, queda una versión y la otra se guarda en `.arsenal-sync-backups/`. Una capacidad, preset o selección cambiada en las dos conserva ambas. Instalá la misma versión en todas las PC.

## Atajos de la Consola

| Atajo | Acción |
| --- | --- |
| Ctrl+Shift+T | Terminal nueva en una pestaña nueva |
| Ctrl+Shift+D | Dividir el panel en dos, lado a lado |
| Ctrl+Shift+E | Dividir el panel en dos, uno arriba del otro |
| Ctrl+Shift+W | Cerrar el panel |
| Ctrl+Shift+F | Buscar en el historial del panel |
| Ctrl+Shift+flechas | Ir al panel en esa dirección |
| Ctrl+Shift+. y , | Panel siguiente y anterior |
| Ctrl+Shift+AvPág, RePág | Pestaña siguiente y anterior |
| Ctrl+Shift+1 a 9 | Ir a esa pestaña |
| Ctrl+C | Copiar la selección (nunca interrumpe) |
| Ctrl+Shift+C | Interrumpir el programa (el Ctrl+C de una terminal común) |
| Ctrl+V, Ctrl+Shift+V | Pegar. Si el programa no usa pegado seguro (DEC 2004) y el texto trae un salto de línea, pide confirmación. |

La misma lista aparece en la leyenda de la Consola (`src/bin/wyss-console-native/keymap.rs`).

## Línea de comandos

Hay una sola ventana. Si ya está abierta, `wyss-console …` abre una pestaña en ella y la trae al frente; si no, la abre y restaura las terminales vivas del host.

| Opción | Qué hace |
|---|---|
| `-e PROGRAMA [ARGS…]` o `-- PROGRAMA [ARGS…]` | Corre el programa en una pestaña nueva; la pestaña se cierra cuando el programa termina. Un único argumento con espacios se toma como línea de shell. |
| `--workdir DIR`, `--working-directory DIR`, `-w DIR` | Carpeta de la pestaña nueva. Sin esta opción se usa la carpeta desde donde se llamó. |
| `--no-terminal` | Abre la ventana en Workspace sin crear una pestaña si no hay nada que restaurar. Al entrar a Consola se crea la primera. |
| `N` (número) | Pestañas a abrir cuando no hay nada que restaurar. |

## Requisitos para compilar

- Rust 1.92 o posterior, Cargo, compilador C y `pkg-config`.
- GTK4 4.14 o posterior y headers de desarrollo.
- `libghostty-vt` de Ghostty 1.4.0 en `third_party/ghostty/` (fuera de git): `lib/libghostty-vt.so.0`, el enlace `lib/libghostty-vt.so` y los headers en `include/ghostty/`. Los genera `tools/build-ghostty-vt.sh ZIG CARPETA_DE_GHOSTTY` con Zig 0.17.0 y el tag `v1.4.0` de Ghostty.
- Python 3 para el generador de traducciones. Credenciales requiere `secret-tool` y un servicio Secret Service disponible en la sesión.

## Compilar desde el código

```sh
cargo build --release --offline --locked
(cd remote && cargo build --release --locked)
target/release/wyss-console
```

La compilación offline requiere que las dependencias del lockfile estén en la caché de Cargo. Si usás `CARGO_TARGET_DIR`, buscá los binarios en su subdirectorio `release/`. La UI usa el socket del host del usuario y puede iniciar el ejecutable que la acompaña.

## Instalar lo compilado y probar

```sh
./install.sh install
./install.sh status
```

La instalación es por usuario. El comando del menú se llama **Wyss Console** y el lanzador de terminal es `~/.local/bin/wyss-console-native`. El instalador copia los tres ejecutables y `libghostty-vt`, y comprueba que la app cargue esa copia. `rollback` intercambia las dos versiones instaladas. `uninstall` retira los archivos administrados y deja el host activo hasta que termine su ciclo normal.

`tools/package-linux.sh CARPETA` arma el paquete de Linux que se publica, `tools/windows/package.sh` el de Windows ([cómo](docs/WINDOWS.md)) y `mobile/build.sh` la app de Android. Al publicar, la etiqueta es `v` y la versión de `Cargo.toml`, y los archivos se llaman `wyss-console-linux-x86_64.tar.gz` y `WyssConsole-setup.exe`: los programas instalados buscan la actualización con esos nombres.

Consultá [Pruebas](docs/TESTING.md) para correr la suite con un entorno aislado.

## Licencia

Podés descargar, instalar y usar Wyss Console gratis, también para trabajar. No se puede vender, modificar ni redistribuir: para compartirla, pasá el enlace a este repositorio. El texto completo está en [LICENSE](LICENSE).
