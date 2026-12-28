# Confluence

Mensajería para teléfonos Linux con Phosh y para el escritorio. Cada cuenta elige su protocolo:

- **Matrix**, con atención especial a **Beeper** y sus puentes (WhatsApp, Telegram, Signal…).
- **WhatsApp web**, vinculado directamente como dispositivo, sin puente ni servidor de por medio.
- **Telegram**, con tu número o un código QR.

Hay dos interfaces sobre el mismo servicio: **GTK 4 con libadwaita** para Phosh, GNOME y similares, y **Qt 6 Quick**
para Plasma, Plasma Mobile, LXQt y Lomiri. Las dos son una columna en el teléfono y lista con conversación lado a
lado en pantallas anchas, y comparten cuentas, historial, stickers y apariencia. Un servicio de fondo
(`confluenced`) mantiene las cuentas conectadas, guarda el historial y avisa de los mensajes nuevos aunque la
ventana esté cerrada; si no lo quieres así, se apaga en los ajustes ([docs/BACKGROUND.md](docs/BACKGROUND.md)).

> No está afiliado a WhatsApp, Meta, Telegram, Beeper ni Matrix.org, ni tiene relación con el producto Confluence
> de Atlassian. Usar un cliente no oficial puede ir contra las condiciones de WhatsApp y acabar en la suspensión de
> la cuenta.

## Qué hace

| | Matrix / Beeper | WhatsApp web | Telegram |
| --- | --- | --- | --- |
| Texto, respuestas, reacciones, ediciones, borrados | sí | sí | sí |
| Fotos, vídeos, audios, archivos, stickers | sí | sí | sí |
| Mensajes de voz con el botón de micrófono | sí (nota de voz por el puente) | sí | sí |
| Confirmaciones de entrega y lectura, «escribiendo…» | sí | sí | sí |
| Historial cifrado | con la clave de recuperación | propio del protocolo | chats en la nube (sin chats secretos) |
| Llamadas de voz y videollamadas 1 a 1 | no | sí | no |
| Llamadas de grupo | no | no (las atiende el teléfono) | no |

## Stickers

Una sola biblioteca para todas las cuentas. El botón de stickers abre un panel compacto: arriba se elige de qué red
se ven (todas, cada red con su icono, o los propios), debajo las categorías (recientes, favoritos, emociones y
paquetes) o el buscador. Tocar envía; **mantener presionado** muestra el sticker en grande con sus acciones.

- Se llenan solos con los favoritos, recientes y paquetes de cada cuenta, y con *Guardar en…* desde el menú de
  cualquier sticker o imagen recibida (una opción por red vinculada).
- Los animados de Telegram (`.tgs` y vídeo) se convierten a WebP animado para verlos y enviarlos por WhatsApp o
  Matrix, y al revés hacia Telegram. El vídeo necesita `ffmpeg` o `gstreamer1.0-tools`.
- Menú → **Gestor de stickers**: ver por red y paquete, añadir a una red o quitar de ella, borrar, **exportar** a
  un archivo de paquete (`.zip`, con sus emojis y nombres) e **importar** imágenes, `.wastickers`, `.zip` o
  carpetas. *Mantener iguales todas las redes* copia a cada red lo que le falta, una sola vez, y sigue copiando
  lo nuevo; *Quitar las copias* lo deshace.
- Límites de cada red: WhatsApp solo deja escribir **favoritos**; en Telegram las copias van a paquetes propios
  de la cuenta («Confluence», «Confluence 2»…, 120 por paquete); en Matrix, al paquete personal (unos 300).

## Apariencia

Menú → **Apariencia**: tema claro, oscuro o el del sistema, temas listos, color de acento (por defecto el del
sistema), color de mis burbujas y de las que recibo, fondo del chat (color o imagen), tamaño del texto y esquinas
de las burbujas. Se aplica al momento y se guarda en `~/.config/confluence/appearance.json`.

## Vincular una cuenta

Menú → **Añadir cuenta** y se elige el protocolo.

- **Matrix**: servidor, usuario y contraseña, o inicio de sesión con el navegador.
- **Beeper**: correo y el código que Beeper envía. Después pide la **clave de recuperación**: sin ella los puentes
  de Beeper no entregan las claves de los mensajes cifrados a la sesión nueva.
- **WhatsApp**: código QR, o el número de teléfono y un código de ocho caracteres.
  - Si el WhatsApp «de verdad» corre en este mismo equipo dentro de **Waydroid** o **Andromeda**, aparece
    *Vincular desde Android en este dispositivo*: Confluence pide el código, lo copia, abre el WhatsApp de Android y,
    si se le deja (pide permiso de administrador), lo teclea en *Dispositivos vinculados*.
- **Telegram**: código QR (*Ajustes → Dispositivos → Vincular dispositivo de escritorio* en el teléfono) o el
  número y el código que Telegram envía. Los paquetes públicos piden tu API ID y API hash de Telegram
  al vincular la primera cuenta. [Cómo obtenerlos](docs/TELEGRAM.md).

### Un WhatsApp de Android en otro idioma

Para teclear el código, Confluence busca los botones de WhatsApp por su texto, y trae los de español e inglés. Los de
otro idioma se le dan en `/etc/confluence/android-labels.json`. Por ejemplo, en alemán:

```json
{
  "more_options": ["Weitere Optionen"],
  "linked_devices": ["Verknüpfte Geräte"],
  "link_device": ["Gerät hinzufügen"],
  "ok": ["OK", "Weiter"],
  "with_number": ["Stattdessen mit Telefonnummer verknüpfen"]
}
```

Son los botones que se tocan, en orden: el menú de los tres puntos, *Dispositivos vinculados*, *Vincular un dispositivo*,
el de la explicación que enseñan algunas versiones y *Vincular con el número de teléfono*. Cada uno lleva una lista, y
vale una parte del texto, con mayúsculas o sin ellas. Los textos cambian con la versión de WhatsApp: cópialos de la
pantalla. Los que falten siguen siendo los de español e inglés, y un archivo mal escrito no se usa. Sin nada de esto, el
código se puede teclear siempre a mano.

## Instalar

[Descargar la versión estable](https://github.com/the-cave-dweller/confluence/releases/latest)
· [Todas las versiones](https://github.com/the-cave-dweller/confluence/releases)

| Entorno | Paquete para teléfono ARM64 | Paquete para PC AMD64 |
| --- | --- | --- |
| Phosh o GNOME | `confluence-gtk_*_arm64.deb` | `confluence-gtk_*_amd64.deb` |
| Plasma, LXQt o Lomiri | `confluence-qt_*_arm64.deb` | `confluence-qt_*_amd64.deb` |

Para usar WhatsApp mediante ARTON, elige el paquete nativo. La integración de Android en Flatpak sigue en pruebas.

Hay un paquete por interfaz y arquitectura: `confluence-gtk` y `confluence-qt`, para `arm64` y `amd64`. Llevan el
mismo servicio y se reemplazan entre sí, sin tocar cuentas ni ajustes. Con los `.deb` junto al script, esto instala
el que corresponde al escritorio (Qt en Plasma, LXQt y Lomiri; GTK en Phosh, GNOME y los demás) y a la máquina:

```bash
tools/install.sh
```

Para forzar una interfaz, `tools/install.sh gtk` o `tools/install.sh qt`. Si hay varias versiones, instala la más
alta. En los artefactos de GitHub Actions el script viene junto a los paquetes: ahí es `sh install.sh`. A mano, por
ejemplo en el teléfono con Phosh (el paquete se compila para la versión de Debian del sistema: FuriOS va sobre
Debian «forky»):

```bash
sudo apt install ./confluence-gtk_*_arm64.deb
```

`apt` trae lo que hace falta, y también lo recomendado, salvo que el sistema esté configurado para no hacerlo:
`gstreamer1.0-pipewire` (las cámaras del teléfono en las videollamadas), `gstreamer1.0-plugins-bad` (quita el eco de
las llamadas), `gstreamer1.0-libav` (la mayoría de los vídeos) y `ffmpeg` (convierte stickers y audios).

Después, basta con abrir la app: si el servicio no está en marcha, lo inicia. Desde el siguiente inicio de sesión
arranca solo, con systemd o, donde no lo hay, por `/etc/xdg/autostart`. En *Ajustes → General → Segundo plano* se puede
quitar eso, y también que siga conectado con la ventana cerrada. Cómo funciona, y cómo iniciarlo y pararlo a mano, está
en [docs/BACKGROUND.md](docs/BACKGROUND.md).

Al actualizar el paquete, el servicio de quien tenga la sesión abierta se reinicia solo con la versión nueva si lo
lleva systemd. Si en *Segundo plano* hay algo apagado, en vez de reiniciarse se para, y vuelve al abrir la app. Si lo
lanzó la app o el arranque de la sesión, sigue el anterior hasta que se abre la app nueva, que lo cambia por el suyo.

### Flatpak para Phosh y el escritorio

La edición GTK también se puede probar como Flatpak para `aarch64` (FuriPhone FLX1s) y `x86_64`.
Con Flatpak y Flathub configurados, desde la carpeta del paquete ejecuta

```bash
flatpak install --user --bundle "./io.github.the_cave_dweller.Confluence-$(uname -m).flatpak"
flatpak run io.github.the_cave_dweller.Confluence
```

Esta edición guarda sus propias cuentas y ajustes. Si usabas el paquete Debian, debes vincular las cuentas
en el Flatpak. Telegram pide tu API ID y API hash la primera vez. Los archivos se eligen a través del portal
de escritorio. Las integraciones con ARTON, Andromeda y Waydroid requieren el paquete Debian.
Consulta [las pruebas y los límites de la edición Flatpak](docs/FLATPAK.md).

## Compilar

Hace falta Rust 1.96 o posterior, `cmake`, un compilador de C y C++, Python 3 y los paquetes de desarrollo de GTK 4
(≥ 4.12), libadwaita (≥ 1.5) y GStreamer, que también usan el servicio y la interfaz Qt; para esta última, Qt 6.8 o
posterior. En Debian: `build-essential cmake pkg-config python3 libgtk-4-dev libadwaita-1-dev libgstreamer1.0-dev
libgstreamer-plugins-base1.0-dev qt6-base-dev qt6-declarative-dev qt6-svg-dev qt6-multimedia-dev`.

El servicio, el programa que dibuja los stickers Lottie y la interfaz GTK:

```bash
cargo build --release
```

La interfaz Qt (detalles en [qt/README.md](qt/README.md)):

```bash
cmake -S qt -B qt/build -DCMAKE_BUILD_TYPE=Release && cmake --build qt/build
```

Los paquetes, uno por interfaz:

```bash
packaging/build-deb.sh gtk
```

```bash
packaging/build-deb.sh qt
```

Los `.deb` quedan en `dist/`. Hay que compilar en la misma versión de Debian a la que va el paquete (en el propio
teléfono, o en un contenedor `arm64` de esa versión) para que las bibliotecas coincidan; el script no empaqueta
binarios de otra arquitectura que la pedida.
`.github/workflows/deb.yml` lo hace en GitHub Actions para `arm64` y `amd64` sobre Debian forky, y deja
`install.sh` junto a los paquetes.

Para generar el Flatpak de la arquitectura actual, instala también `flatpak`, `appstream`, `appstream-util`
y `desktop-file-utils`. Ejecuta `packaging/build-flatpak.sh`. El paquete y su suma SHA-256 quedan en `dist/`.
El flujo manual `Flatpak` de GitHub Actions compila y prueba las dos arquitecturas.
Los paquetes de prueba quedan fuera de la publicación estable. La prueba de comunicación con
Android utiliza un proveedor simulado.

## Publicaciones automáticas

Cada envío a `main` compila los paquetes nativos de ambas interfaces y arquitecturas.
GitHub publica la versión estable al terminar las pruebas y comprobar las descargas.
Si la versión ya existe, el nuevo commit recibe una compilación preliminar independiente.
Las etiquetas estables y sus archivos se conservan.

## Partes

| Carpeta | Qué es |
| --- | --- |
| `crates/confluence-core` | Modelo de datos, protocolo entre servicio y app, contrato de los protocolos |
| `crates/confluence-daemon` | `confluenced`: cuentas, base de datos, notificaciones, zócalo de control |
| `crates/confluence-matrix` | Matrix sobre `matrix-sdk`, con el acceso de Beeper |
| `crates/confluence-whatsapp` | WhatsApp web sobre `whatsapp-rust`, con llamadas |
| `crates/confluence-telegram` | Telegram sobre `grammers` |
| `crates/confluence-convert` | Conversión de stickers animados entre Lottie, WebM y WebP, y de audios y notas de voz; `confluence-lottie`, el programa que dibuja los Lottie para el servicio |
| `crates/confluence-app` | `confluence`: la interfaz GTK 4 con libadwaita |
| `qt` | La interfaz Qt 6 Quick, cliente del mismo servicio |
| `third_party` | `rasterlottie` con una corrección, dicha en su `CONFLUENCE.md` |
| `packaging` | Paquetes `.deb` y ayudante de vinculación con Android |
| `tools` | `install.sh`: instala el paquete que corresponde al escritorio. `third_party_notices.py`: las licencias de las bibliotecas, para los paquetes |
| `tests` | Pruebas del servicio y del empaquetado y capturas de la interfaz, en carpetas aisladas |

Los datos de las cuentas y los stickers están en `~/.local/share/confluence`, los ajustes en `~/.config/confluence`,
lo descargado en `~/.cache/confluence`.

## Pruebas

```bash
cargo test --workspace
```

```bash
python3 tests/packaging_smoke.py
```

```bash
python3 tests/android_link_test.py
```

```bash
python3 tests/daemon_smoke.py
```

```bash
python3 tests/ui_shots.py /var/tmp/confluence-capturas 400x760
```

La segunda prueba los scripts de empaquetado e instalación sin instalar nada, y la tercera el ayudante de vinculación
con un Android fingido. Las dos últimas usan una cuenta de
demostración sin red (`CONFLUENCE_DEMO=1` la muestra también en *Añadir cuenta*) y los programas ya compilados:
`cargo test` no los compila, así que antes hace falta `cargo build` o `cargo build --release`. Usan el que se haya
compilado más tarde de los dos y dicen cuál; para elegir otro, `python3 tests/daemon_smoke.py RUTA/confluenced`, o
la carpeta de los binarios como cuarto argumento de `tests/ui_shots.py`.

## Licencia

El código propio de Confluence se publica con la [licencia MIT](LICENSE).
Puedes usarlo, modificarlo y distribuirlo, incluso en productos comerciales.
Conserva el aviso de autor y la licencia en las copias o partes sustanciales.
Las bibliotecas de terceros conservan sus propias licencias, incluidas en los paquetes.

Para contribuir, lee [CONTRIBUTING.md](CONTRIBUTING.md).
