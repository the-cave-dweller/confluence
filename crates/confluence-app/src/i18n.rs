//! Interface strings. Source strings are English; the table below holds the
//! Spanish ones. New strings go at the end of the table.

use std::collections::HashMap;
use std::sync::OnceLock;

const ES: &[(&str, &str)] = &[
    ("Chats", "Chats"),
    ("Search", "Buscar"),
    ("Add account", "Añadir cuenta"),
    ("Accounts", "Cuentas"),
    ("About Confluence", "Acerca de Confluence"),
    ("No accounts yet", "Aún no hay cuentas"),
    ("Link a Matrix or WhatsApp account to start.", "Vincula una cuenta de Matrix o de WhatsApp para empezar."),
    ("No chats yet", "Aún no hay chats"),
    ("Chats appear here as they sync.", "Los chats aparecen aquí a medida que se sincronizan."),
    ("Select a chat", "Elige un chat"),
    ("Message", "Mensaje"),
    ("Send", "Enviar"),
    ("Record a voice message", "Grabar un mensaje de voz"),
    ("Attach a file", "Adjuntar un archivo"),
    ("Discard recording", "Descartar la grabación"),
    ("Send recording", "Enviar la grabación"),
    ("Voice call", "Llamada de voz"),
    ("Video call", "Videollamada"),
    ("typing…", "escribiendo…"),
    ("{} is typing…", "{} está escribiendo…"),
    ("Connecting…", "Conectando…"),
    ("Offline", "Sin conexión"),
    ("Online", "Conectado"),
    ("Needs to be linked again", "Hay que volver a vincularla"),
    ("Background service not reachable", "No se alcanza el servicio de fondo"),
    ("Message deleted", "Mensaje eliminado"),
    ("Download", "Descargar"),
    ("Open", "Abrir"),
    ("Reply", "Responder"),
    ("Copy", "Copiar"),
    ("Replying to {}", "Respondiendo a {}"),
    ("You", "Tú"),
    ("Today", "Hoy"),
    ("Yesterday", "Ayer"),
    ("Missed call", "Llamada perdida"),
    ("Missed video call", "Videollamada perdida"),
    ("Remove", "Quitar"),
    ("Remove account?", "¿Quitar la cuenta?"),
    (
        "This signs the account out here and deletes its messages from this device.",
        "Se cierra la sesión de la cuenta aquí y se borran sus mensajes de este dispositivo.",
    ),
    ("Cancel", "Cancelar"),
    ("Choose a protocol", "Elige un protocolo"),
    ("Matrix", "Matrix"),
    ("Any Matrix homeserver", "Cualquier servidor de Matrix"),
    ("Beeper", "Beeper"),
    ("Matrix with Beeper's bridges", "Matrix con los puentes de Beeper"),
    ("WhatsApp", "WhatsApp"),
    ("Direct, as a linked device", "Directo, como dispositivo vinculado"),
    ("Demo", "Demostración"),
    ("Offline sample account", "Cuenta de muestra sin conexión"),
    ("Homeserver", "Servidor"),
    ("User", "Usuario"),
    ("Password", "Contraseña"),
    ("Sign in", "Iniciar sesión"),
    ("Sign in with the browser", "Iniciar sesión con el navegador"),
    ("E-mail", "Correo"),
    ("Send code", "Enviar código"),
    ("Code", "Código"),
    ("Continue", "Continuar"),
    ("Link with a QR code", "Vincular con código QR"),
    ("Scan it from WhatsApp on your phone", "Se escanea desde WhatsApp en el teléfono"),
    ("Link with the phone number", "Vincular con el número de teléfono"),
    ("Type a code in WhatsApp on your phone", "Se escribe un código en WhatsApp en el teléfono"),
    ("Link from Android on this device", "Vincular desde Android en este dispositivo"),
    (
        "Uses WhatsApp inside Waydroid or Andromeda",
        "Usa el WhatsApp que hay dentro de Waydroid o Andromeda",
    ),
    ("Phone number with country code", "Número con prefijo del país"),
    ("Get code", "Pedir código"),
    (
        "In WhatsApp open Linked devices, choose Link a device and scan this code.",
        "En WhatsApp abre Dispositivos vinculados, elige Vincular un dispositivo y escanea este código.",
    ),
    (
        "In WhatsApp open Linked devices, choose Link a device, then Link with phone number, and type this code.",
        "En WhatsApp abre Dispositivos vinculados, elige Vincular un dispositivo, luego Vincular con el número de teléfono, y escribe este código.",
    ),
    ("Open this address to continue:", "Abre esta dirección para continuar:"),
    ("Open in browser", "Abrir en el navegador"),
    ("Linked", "Vinculada"),
    ("Could not link the account", "No se pudo vincular la cuenta"),
    ("Recovery key", "Clave de recuperación"),
    ("Unlock encrypted history", "Desbloquear el historial cifrado"),
    (
        "Enter the account's recovery key to read encrypted messages on this device.",
        "Escribe la clave de recuperación de la cuenta para leer los mensajes cifrados en este dispositivo.",
    ),
    ("Unlock", "Desbloquear"),
    ("Encrypted history is locked", "El historial cifrado está bloqueado"),
    ("Calling…", "Llamando…"),
    ("Incoming call", "Llamada entrante"),
    ("Incoming video call", "Videollamada entrante"),
    ("Call ended", "Llamada terminada"),
    ("Accept", "Aceptar"),
    ("Decline", "Rechazar"),
    ("Hang up", "Colgar"),
    ("Mute", "Silenciar"),
    ("Camera", "Cámara"),
    ("Could not send the file", "No se pudo enviar el archivo"),
    ("Could not record audio", "No se pudo grabar el audio"),
    ("Could not play the audio", "No se pudo reproducir el audio"),
    ("Messaging for Matrix, WhatsApp and Telegram", "Mensajería para Matrix, WhatsApp y Telegram"),
    ("Photo", "Foto"),
    ("Video", "Vídeo"),
    ("Audio", "Audio"),
    ("Voice message", "Mensaje de voz"),
    ("Sticker", "Sticker"),
    ("File", "Archivo"),
    ("Load older messages", "Cargar mensajes anteriores"),
    ("Back", "Atrás"),
    ("Menu", "Menú"),
    ("Not sent", "No enviado"),
    ("edited", "editado"),
    // Progress lines the daemon's backends send while linking an account.
    ("Enter the code Beeper sent to your e-mail", "Escribe el código que Beeper envió a tu correo"),
    (
        "That code is not valid. Enter the code Beeper sent to your e-mail",
        "Ese código no es válido. Escribe el código que Beeper envió a tu correo",
    ),
    ("Asking for a new code…", "Pidiendo un código nuevo…"),
    ("Checking the code…", "Comprobando el código…"),
    ("Connecting to WhatsApp…", "Conectando con WhatsApp…"),
    ("Contacting Beeper…", "Contactando con Beeper…"),
    ("Linking…", "Vinculando…"),
    ("Looking for the server…", "Buscando el servidor…"),
    ("Preparing the demo account", "Preparando la cuenta de demostración"),
    ("Signing in…", "Iniciando sesión…"),
    ("Encrypted message, waiting for its key", "Mensaje cifrado, a la espera de su clave"),
    ("Open WhatsApp for Android", "Abrir WhatsApp de Android"),
    ("Type it for me", "Escribirlo por mí"),
    ("Code copied", "Código copiado"),
    (
        "WhatsApp for Android runs on this device: open it and paste the code, or let Confluence type it.",
        "WhatsApp de Android corre en este dispositivo: ábrelo y pega el código, o deja que Confluence lo escriba.",
    ),
    ("Could not type the code; enter it by hand.", "No se pudo escribir el código; escríbelo a mano."),
    ("Stickers", "Stickers"),
    ("Send sticker", "Enviar sticker"),
    ("Add stickers", "Añadir stickers"),
    ("Import pictures or packs…", "Importar imágenes o paquetes…"),
    ("Import a folder…", "Importar una carpeta…"),
    ("Recent", "Recientes"),
    ("Favourites", "Favoritos"),
    ("All stickers", "Todos los stickers"),
    ("The stickers you send appear here.", "Los stickers que envíes aparecen aquí."),
    ("Hold a sticker to add it to your favourites.", "Mantén pulsado un sticker para añadirlo a tus favoritos."),
    (
        "No stickers yet. Save the ones you receive, or import pictures and packs with +.",
        "Aún no hay stickers. Guarda los que recibas, o importa imágenes y paquetes con +.",
    ),
    ("Add to favourites", "Añadir a favoritos"),
    ("Remove from favourites", "Quitar de favoritos"),
    ("Delete sticker", "Borrar el sticker"),
    ("Stickers added: {}", "Stickers añadidos: {}"),
    ("Could not import the stickers", "No se pudieron importar los stickers"),
    ("No stickers found there", "Ahí no hay stickers"),
    ("Pictures and sticker packs", "Imágenes y paquetes de stickers"),
    ("Save to stickers", "Guardar en stickers"),
    ("Sticker saved", "Sticker guardado"),
    ("Could not save the sticker", "No se pudo guardar el sticker"),
    ("Could not send the sticker", "No se pudo enviar el sticker"),
    ("Search stickers", "Buscar stickers"),
    ("Emoji, pack or word", "Emoji, paquete o palabra"),
    ("No sticker matches.", "Ningún sticker coincide."),
    ("All networks", "Todas las redes"),
    ("My stickers", "Mis stickers"),
    ("Save in {}", "Guardar en {}"),
    ("Love", "Amor"),
    ("Happy", "Alegría"),
    ("Sad", "Tristeza"),
    ("Angry", "Enojo"),
    ("Celebration", "Celebración"),
    ("Greetings", "Saludos"),
    ("Beeper", "Beeper"),
    ("Telegram", "Telegram"),
    ("Appearance", "Apariencia"),
    ("Theme", "Tema"),
    ("Light or dark", "Claro u oscuro"),
    ("Follow the system", "Según el sistema"),
    ("Light", "Claro"),
    ("Dark", "Oscuro"),
    ("Colours", "Colores"),
    ("Accent colour", "Color de acento"),
    ("The system's", "El del sistema"),
    ("My bubbles", "Mis burbujas"),
    ("From the accent colour", "Según el color de acento"),
    ("Bubbles I receive", "Burbujas que recibo"),
    ("From the theme", "Según el tema"),
    ("Chat background", "Fondo del chat"),
    ("Background picture", "Imagen de fondo"),
    ("Choose…", "Elegir…"),
    ("None", "Ninguna"),
    ("Pictures", "Imágenes"),
    ("Back to the default", "Volver al predeterminado"),
    ("Ready-made themes", "Temas predefinidos"),
    ("System", "Sistema"),
    ("Ocean", "Océano"),
    ("Forest", "Bosque"),
    ("Sunset", "Atardecer"),
    ("Grape", "Uva"),
    ("Rose", "Rosa"),
    ("Sand", "Arena"),
    ("Messages", "Mensajes"),
    ("Text size", "Tamaño del texto"),
    ("Bubble corners", "Esquinas de las burbujas"),
    ("Sticker manager", "Gestor de stickers"),
    ("Keep all networks alike", "Mantener iguales todas las redes"),
    ("Remove the copies", "Quitar las copias"),
    ("All packs", "Todos los paquetes"),
    ("Select all shown", "Seleccionar todo lo mostrado"),
    ("No stickers here", "Aquí no hay stickers"),
    (
        "Save the ones you receive, or import pictures and packs from the sticker panel.",
        "Guarda los que recibas, o importa imágenes y paquetes desde el panel de stickers.",
    ),
    ("Delete from the library", "Borrar de la biblioteca"),
    ("Take out of…", "Quitar de…"),
    ("Add to…", "Añadir a…"),
    ("Copying… {} left", "Copiando… pendientes: {}"),
    ("Up to date", "Al día"),
    ("Every network already has every sticker", "Todas las redes ya tienen todos los stickers"),
    ("Missing: {}", "Faltan: {}"),
    ("{} could not be copied", "Sin copiar: {}"),
    ("Nothing is missing right now.", "Ahora mismo no falta nada."),
    ("Stickers that will be copied:", "Stickers que se van a copiar:"),
    (
        "From then on new stickers are copied on their own, each only once. On networks without packs of your own the copies show among your favourites.",
        "A partir de ahí los stickers nuevos se copian solos, cada uno una sola vez. En las redes sin paquetes propios las copias aparecen entre tus favoritos.",
    ),
    ("Keep all networks alike?", "¿Mantener iguales todas las redes?"),
    ("Synchronise", "Sincronizar"),
    (
        "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.",
        "Se quitarán de las redes las {} copias que hizo la sincronización. Los stickers siguen en la biblioteca.",
    ),
    ("Remove the copies?", "¿Quitar las copias?"),
    (
        "{} stickers will be deleted from the library and from the networks where they can be removed.",
        "Se borrarán {} stickers de la biblioteca y de las redes donde se puedan quitar.",
    ),
    ("Delete the stickers?", "¿Borrar los stickers?"),
    ("Delete", "Borrar"),
    ("{} stickers could not be changed", "No se pudieron cambiar {} stickers"),
    ("{} selected", "Seleccionados: {}"),
    ("Export to a file…", "Exportar a un archivo…"),
    ("Stickers exported: {}", "Stickers exportados: {}"),
    ("Could not export the stickers", "No se pudieron exportar los stickers"),
    ("Direct, with your phone number or a QR code", "Directo, con tu número o un código QR"),
    ("Sign in with a QR code", "Entrar con un código QR"),
    ("API ID", "API ID"),
    ("API hash", "API hash"),
    ("API credentials", "Credenciales de API"),
    ("Or with your phone number:", "O con tu número de teléfono:"),
    ("Needed the first time", "Hacen falta la primera vez"),
    (
        "Telegram asks every program for its own credentials. Get yours at my.telegram.org, under API development tools.",
        "Telegram pide a cada programa sus propias credenciales. Consigue las tuyas en my.telegram.org, en «API development tools».",
    ),
    (
        "In Telegram on your phone open Settings, Devices, Link desktop device and scan this code.",
        "En Telegram en tu teléfono abre Ajustes, Dispositivos, Vincular dispositivo de escritorio y escanea este código.",
    ),
    ("Connecting to Telegram…", "Conectando con Telegram…"),
    ("Signing in…", "Iniciando sesión…"),
    ("Checking the code…", "Comprobando el código…"),
    ("Checking the password…", "Comprobando la contraseña…"),
    ("Enter the code Telegram sent to your other devices", "Escribe el código que Telegram envió a tus otros dispositivos"),
    ("Enter the code you got by SMS", "Escribe el código que te llegó por SMS"),
    ("Enter the code from the phone call", "Escribe el código de la llamada"),
    ("Enter the number that has just called you", "Escribe el número que te acaba de llamar"),
    ("Enter the code you got on Fragment", "Escribe el código que te llegó en Fragment"),
    ("Enter the word you got by SMS", "Escribe la palabra que te llegó por SMS"),
    ("Enter the phrase you got by SMS", "Escribe la frase que te llegó por SMS"),
    ("That code has expired and another one is on its way.", "Ese código caducó y ya va otro en camino."),
    ("That code is not right.", "Ese código no es correcto."),
    ("That password is not right.", "Esa contraseña no es correcta."),
    ("Enter your two-step verification password", "Escribe tu contraseña de verificación en dos pasos"),
    (
        "Telegram needs API credentials: get an api_id and api_hash at https://my.telegram.org (API development tools) and enter them here",
        "Telegram necesita credenciales de API: consigue un api_id y un api_hash en https://my.telegram.org («API development tools») y escríbelos aquí",
    ),
    (
        "this number has no Telegram account; create one with the Telegram app on a phone first",
        "este número no tiene cuenta de Telegram; créala primero con la aplicación de Telegram en un teléfono",
    ),
    ("Telegram does not answer; check the network and try again", "Telegram no responde; revisa la red y vuelve a intentarlo"),
    (
        "Reserved Commerce Covenant 1.0\n\nFree of charge for personal, non-commercial use. The author reserves commercial rights: any other use needs written permission.\n\nThe full text is in /usr/share/doc/confluence/LICENSE.",
        "Reserved Commerce Covenant 1.0\n\nGratis para uso personal, no comercial. El autor se reserva los derechos comerciales: cualquier otro uso necesita permiso por escrito.\n\nEl texto completo está en /usr/share/doc/confluence/LICENSE.",
    ),
    // More texts of the interface itself.
    (
        "The background service is from another version of Confluence. Restart it or the device.",
        "El servicio de fondo es de otra versión de Confluence. Reinícialo o reinicia el dispositivo.",
    ),
    ("Removing the copies… {} left", "Quitando las copias… quedan: {}"),
    (
        "The copy made by the sync will be removed from the networks. The stickers stay in the library.",
        "Se quitará de las redes la copia que hizo la sincronización. Los stickers siguen en la biblioteca.",
    ),
    (
        "{} sticker will be deleted from the library and from the networks where it can be removed.",
        "Se borrará {} sticker de la biblioteca y de las redes donde se pueda quitar.",
    ),
    ("{} sticker could not be changed", "No se pudo cambiar {} sticker"),
    ("{} is not connected: the stickers were not added", "Sin conexión con {}: no se añadieron los stickers"),
    ("not connected to the background service", "sin conexión con el servicio de fondo"),
    ("the background service went away", "el servicio de fondo dejó de responder"),
    (
        "the background service gave an answer that is not understood: {}",
        "el servicio de fondo dio una respuesta que no se entiende: {}",
    ),
    ("background service: {}", "servicio de fondo: {}"),
    // What the daemon and the networks say: why linking an account failed,
    // what they ask for, why something could not be done, and what stands
    // for a message that cannot be shown.
    ("cancelled", "cancelado"),
    ("no such account", "no existe esa cuenta"),
    ("no such login", "no existe ese inicio de sesión"),
    ("account {} is not connected", "la cuenta {} no está conectada"),
    ("this build has no {} support", "esta compilación no admite {}"),
    ("the demo was asked to fail", "se pidió a la demostración que fallara"),
    ("empty message", "mensaje vacío"),
    ("deadline has elapsed", "se agotó el tiempo de espera"),
    (
        "enter the homeserver, or a full user id such as @name:example.org",
        "escribe el servidor, o un identificador completo como @nombre:example.org",
    ),
    ("could not find a Matrix server at {}", "no se encontró un servidor de Matrix en {}"),
    ("could not clear the previous session", "no se pudo borrar la sesión anterior"),
    ("could not create the account's directory", "no se pudo crear la carpeta de la cuenta"),
    ("could not set up the session", "no se pudo preparar la sesión"),
    ("the server did not return a session", "el servidor no devolvió una sesión"),
    ("the server does not answer", "el servidor no responde"),
    (
        "this server has no password login; sign in with the browser",
        "este servidor no admite entrar con contraseña; inicia sesión con el navegador",
    ),
    (
        "this server has no browser login; use a user name and password",
        "este servidor no admite entrar con el navegador; usa un nombre de usuario y una contraseña",
    ),
    ("the server rejected the user name or password", "el servidor rechazó el usuario o la contraseña"),
    ("this account has been deactivated", "esta cuenta está desactivada"),
    ("too many attempts; wait a few minutes", "demasiados intentos; espera unos minutos"),
    ("could not sign in", "no se pudo iniciar sesión"),
    ("could not load older messages", "no se pudieron cargar los mensajes anteriores"),
    ("enter the e-mail address of the Beeper account", "escribe el correo de la cuenta de Beeper"),
    ("could not reach Beeper", "no se pudo contactar con Beeper"),
    ("could not read Beeper's answer", "no se pudo leer la respuesta de Beeper"),
    ("wrong code", "código incorrecto"),
    ("Beeper did not return a login request", "Beeper no devolvió una solicitud de inicio de sesión"),
    ("Beeper did not return a login token", "Beeper no devolvió una credencial de inicio de sesión"),
    ("Beeper answered with HTTP {}", "Beeper respondió con HTTP {}"),
    ("enter the phone number with its country code", "escribe el número de teléfono con el prefijo del país"),
    ("not a WhatsApp login", "no es un inicio de sesión de WhatsApp"),
    ("WhatsApp did not link this device", "WhatsApp no vinculó este dispositivo"),
    ("update WhatsApp on the phone and try again", "actualiza WhatsApp en el teléfono y vuelve a intentarlo"),
    ("the connection ended while linking", "la conexión se cortó durante la vinculación"),
    ("the time to link the phone ran out", "se agotó el tiempo para vincular el teléfono"),
    ("the WhatsApp client is gone", "el cliente de WhatsApp ya no está"),
    ("WhatsApp is offline", "WhatsApp está sin conexión"),
    ("WhatsApp is not connected", "WhatsApp no está conectado"),
    (
        "the phone did not answer; it has to be online to send older messages",
        "el teléfono no respondió; tiene que estar conectado para enviar mensajes anteriores",
    ),
    ("not a Telegram login", "no es un inicio de sesión de Telegram"),
    ("Telegram did not say who signed in", "Telegram no dijo quién inició sesión"),
    ("Telegram keeps sending us to other servers", "Telegram sigue mandándonos a otros servidores"),
    ("enter both the api_id and the api_hash", "escribe tanto el api_id como el api_hash"),
    (
        "those API credentials are not valid: the api_id is a number and the api_hash has 32 hexadecimal digits",
        "esas credenciales de API no son válidas: el api_id es un número y el api_hash tiene 32 dígitos hexadecimales",
    ),
    (
        "Telegram does not accept those API credentials; check them at my.telegram.org",
        "Telegram no acepta esas credenciales de API; revísalas en my.telegram.org",
    ),
    (
        "Telegram blocked those API credentials because they were made public",
        "Telegram bloqueó esas credenciales de API porque se hicieron públicas",
    ),
    (
        "Telegram does not accept that phone number; enter it with its country code",
        "Telegram no acepta ese número de teléfono; escríbelo con el prefijo del país",
    ),
    ("Telegram banned this phone number", "Telegram vetó este número de teléfono"),
    (
        "too many attempts; wait some hours before trying again",
        "demasiados intentos; espera unas horas antes de volver a intentarlo",
    ),
    ("Telegram asks for a newer version of this program", "Telegram pide una versión más nueva de este programa"),
    (
        "Telegram wants an e-mail address for this account; add it with the Telegram app first",
        "Telegram quiere un correo para esta cuenta; añádelo primero con la aplicación de Telegram",
    ),
    (
        "Telegram asks to pay for the code of this number; sign in with a QR code instead",
        "Telegram pide pagar por el código de este número; entra con un código QR",
    ),
    (
        "Telegram checks this account's password in a way not supported here",
        "Telegram comprueba la contraseña de esta cuenta de una forma que aquí no se admite",
    ),
    ("signing in", "al iniciar sesión"),
    ("the time to scan the code ran out", "se agotó el tiempo para escanear el código"),
    ("the connection to Telegram failed", "falló la conexión con Telegram"),
    ("Telegram is offline", "Telegram está sin conexión"),
    (
        "Telegram asks to wait 1 seconds before trying again",
        "Telegram pide esperar 1 segundo antes de volver a intentarlo",
    ),
    (
        "Telegram asks to wait {} seconds before trying again",
        "Telegram pide esperar {} segundos antes de volver a intentarlo",
    ),
    (
        "Telegram asks to wait {} minutes before trying again",
        "Telegram pide esperar {} minutos antes de volver a intentarlo",
    ),
    (
        "Telegram asks to wait {} hours before trying again",
        "Telegram pide esperar {} horas antes de volver a intentarlo",
    ),
    ("this group is in slow mode, wait {} seconds", "este grupo está en modo lento, espera {} segundos"),
    ("this group is in slow mode, wait {} minutes", "este grupo está en modo lento, espera {} minutos"),
    ("this group is in slow mode, wait {} hours", "este grupo está en modo lento, espera {} horas"),
    ("the text is too long for Telegram", "el texto es demasiado largo para Telegram"),
    ("you may not write in this chat", "no puedes escribir en este chat"),
    (
        "this person cannot be written to: one of you blocked the other",
        "no se puede escribir a esta persona: uno de los dos bloqueó al otro",
    ),
    (
        "Telegram limited this account for writing to too many strangers",
        "Telegram limitó esta cuenta por escribir a demasiados desconocidos",
    ),
    ("this chat does not allow that reaction", "este chat no admite esa reacción"),
    ("you are no longer in this chat", "ya no estás en este chat"),
    ("this chat does not allow that kind of message", "este chat no admite ese tipo de mensaje"),
    ("Enter the code sent to {}", "Escribe el código enviado a {}"),
    (
        "Enter the last {} digits of the number that has just called you",
        "Escribe los últimos {} dígitos del número que te acaba de llamar",
    ),
    ("Poll", "Encuesta"),
    ("Call", "Llamada"),
    ("Verification request", "Solicitud de verificación"),
    ("View-once message, open it on your phone", "Mensaje de una sola vista, ábrelo en tu teléfono"),
    ("Location", "Ubicación"),
    ("Contacts", "Contactos"),
    ("Poll: untitled", "Encuesta: sin título"),
    ("Poll: {}", "Encuesta: {}"),
    ("Sticker pack: untitled", "Paquete de stickers: sin título"),
    ("Sticker pack: {}", "Paquete de stickers: {}"),
    ("Live location", "Ubicación en tiempo real"),
    ("Group invitation", "Invitación a un grupo"),
    ("Event", "Evento"),
    ("Product", "Producto"),
    ("Order", "Pedido"),
    ("Business message", "Mensaje de empresa"),
    ("Payment", "Pago"),
    ("Payment request", "Solicitud de pago"),
    ("Scheduled call", "Llamada programada"),
    ("Channel invitation", "Invitación a un canal"),
    ("Encrypted message, open it on your phone", "Mensaje cifrado, ábrelo en tu teléfono"),
    ("Message only available on your phone", "Mensaje disponible solo en tu teléfono"),
    ("Waiting for this message", "A la espera de este mensaje"),
    ("Checklist: {}", "Lista de tareas: {}"),
    ("Game: {}", "Juego: {}"),
    ("Invoice: {}", "Factura: {}"),
    ("Paid media", "Contenido de pago"),
    ("Story", "Historia"),
    ("Giveaway", "Sorteo"),
    ("Live stream", "Transmisión en directo"),
    ("Message not supported here", "Mensaje que aquí no se admite"),
    ("Expired photo", "Foto caducada"),
    ("Disappearing photo, open it on the phone", "Foto temporal, ábrela en el teléfono"),
    ("Expired voice message", "Mensaje de voz caducado"),
    ("Expired video", "Vídeo caducado"),
    ("Expired file", "Archivo caducado"),
    ("Disappearing voice message, open it on the phone", "Mensaje de voz temporal, ábrelo en el teléfono"),
    ("Disappearing video, open it on the phone", "Vídeo temporal, ábrelo en el teléfono"),
    ("Disappearing file, open it on the phone", "Archivo temporal, ábrelo en el teléfono"),
    ("Motion", "Movimiento"),
    ("Animations", "Animaciones"),
    ("Always on", "Siempre activadas"),
    ("Off", "Desactivadas"),
    ("The system has them off", "El sistema las tiene desactivadas"),
    ("Animated stickers", "Stickers animados"),
    ("Always play", "Reproducir siempre"),
    ("Play on tap", "Reproducir al tocar"),
    ("Never play", "No reproducir"),
    ("Downloading…", "Descargando…"),
    ("Could not download", "No se pudo descargar"),
    ("No longer on the server", "Ya no está en el servidor"),
    ("{} of {}", "{} de {}"),
    ("Try again", "Reintentar"),
    ("Play", "Reproducir"),
    ("Pause", "Pausar"),
    ("Stop", "Detener"),
    ("Playback speed", "Velocidad de reproducción"),
    ("Close", "Cerrar"),
    ("Recording too short", "Grabación demasiado corta"),
    (
        "Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base).",
        "Los mensajes de voz necesitan el complemento Opus de GStreamer (gstreamer1.0-plugins-base).",
    ),
    ("Could not play the video", "No se pudo reproducir el vídeo"),
    (
        "This video needs a decoder that is not installed (gstreamer1.0-libav).",
        "Este vídeo necesita un decodificador que no está instalado (gstreamer1.0-libav).",
    ),
    ("Open with another application", "Abrir con otra aplicación"),
    ("Save a copy…", "Guardar una copia…"),
    ("Delete from this device", "Borrar de este dispositivo"),
    ("Could not save the file", "No se pudo guardar el archivo"),
    ("Could not open the file", "No se pudo abrir el archivo"),
    ("Previous", "Anterior"),
    ("Next", "Siguiente"),
    ("Full screen", "Pantalla completa"),
    ("The account is not connected", "La cuenta no está conectada"),
    ("The download stopped responding", "La descarga dejó de responder"),
    ("Not enough free space", "No hay espacio libre suficiente"),
    ("Cancelled", "Cancelado"),
    ("The file is no longer on the server", "El archivo ya no está en el servidor"),
    ("Connection lost", "Se perdió la conexión"),
    (
        "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)",
        "Este audio no es Ogg/Opus y no hay ningún conversor instalado (ffmpeg o gstreamer1.0-tools)",
    ),
    ("Too long for a voice message", "Demasiado largo para un mensaje de voz"),
    ("Could not convert the audio", "No se pudo convertir el audio"),
    ("The service stopped before this was sent", "El servicio se detuvo antes de enviar esto"),
    ("The phone did not send the file again; it has to be online", "El teléfono no volvió a enviar el archivo; tiene que estar conectado"),
    ("Could not save the settings", "No se pudieron guardar los ajustes"),
    ("Too late to cancel", "Ya es tarde para cancelar"),
    ("Settings", "Ajustes"),
    ("Media", "Multimedia"),
    ("Storage", "Almacenamiento"),
    ("Privacy", "Privacidad"),
    ("The background service is from an older version", "El servicio en segundo plano es de una versión anterior"),
    ("Restart it to use these settings. Messages are not lost.", "Reinícialo para usar estos ajustes. Los mensajes no se pierden."),
    ("Restart the service", "Reiniciar el servicio"),
    ("Automatic download", "Descarga automática"),
    ("Connection now: Wi-Fi or cable", "Conexión actual: Wi-Fi o cable"),
    ("Connection now: mobile data (metered)", "Conexión actual: datos móviles (de uso medido)"),
    ("On Wi-Fi or cable", "Con Wi-Fi o cable"),
    ("On mobile data", "Con datos móviles"),
    ("Voice messages", "Mensajes de voz"),
    ("Audio files", "Archivos de audio"),
    ("Videos", "Vídeos"),
    ("Files", "Archivos"),
    ("Largest file", "Tamaño máximo"),
    ("No limit", "Sin límite"),
    ("Private chats", "Chats privados"),
    ("Groups", "Grupos"),
    ("Channels", "Canales"),
    ("Stickers always download.", "Los stickers se descargan siempre."),
    ("up to {}", "hasta {}"),
    ("Nothing", "Nada"),
    ("Play the next one automatically", "Reproducir el siguiente automáticamente"),
    ("Converter for voice messages", "Conversor para mensajes de voz"),
    (
        "Not installed. Audio files that are not Ogg/Opus cannot be sent as voice messages. Install ffmpeg or gstreamer1.0-tools.",
        "No instalado. Los audios que no sean Ogg/Opus no se pueden enviar como mensajes de voz. Instala ffmpeg o gstreamer1.0-tools.",
    ),
    ("On this device", "En este dispositivo"),
    ("1 file", "1 archivo"),
    ("{} files", "{} archivos"),
    ("Voice messages and audio", "Mensajes de voz y audio"),
    ("Stickers received", "Stickers recibidos"),
    ("Other files", "Otros archivos"),
    ("Previews and avatars", "Vistas previas y avatares"),
    ("Sticker library", "Biblioteca de stickers"),
    ("Messages and accounts", "Mensajes y cuentas"),
    ("Free space", "Espacio libre"),
    ("Clear downloaded files…", "Borrar archivos descargados…"),
    ("Clear downloaded files?", "¿Borrar los archivos descargados?"),
    ("Which", "Cuáles"),
    ("All of them", "Todos"),
    ("Older than a week", "De hace más de una semana"),
    ("Older than a month", "De hace más de un mes"),
    (
        "Messages stay. Files are downloaded again when you open them, if the network still has them.",
        "Los mensajes se quedan. Los archivos se vuelven a descargar al abrirlos, si la red aún los tiene.",
    ),
    ("Clear", "Vaciar"),
    ("Freed {}", "Se liberaron {}"),
    ("Nothing to clear", "No hay nada que borrar"),
    ("Delete automatically", "Borrado automático"),
    (
        "Files leave this device after the time you choose. Messages stay, and a file is downloaded again when you open it. WhatsApp keeps files for a limited time: an old one may not come back.",
        "Los archivos salen de este dispositivo pasado el tiempo que elijas. Los mensajes se quedan, y un archivo se vuelve a descargar al abrirlo. WhatsApp guarda los archivos un tiempo limitado: uno antiguo puede no volver.",
    ),
    ("Never", "Nunca"),
    ("After 1 day", "Tras 1 día"),
    ("After 3 days", "Tras 3 días"),
    ("After 1 week", "Tras 1 semana"),
    ("After 1 month", "Tras 1 mes"),
    ("After 3 months", "Tras 3 meses"),
    ("After {} days", "Tras {} días"),
    ("Also files I sent", "También los archivos que envié"),
    ("Keep at most", "Guardar como máximo"),
    ("Delete files older than {} now and from now on?", "¿Borrar ahora, y de aquí en adelante, los archivos de más de {}?"),
    (
        "Delete the oldest files now and from now on, to stay under {}?",
        "¿Borrar ahora, y de aquí en adelante, los archivos más antiguos para no pasar de {}?",
    ),
    ("1 day", "1 día"),
    ("3 days", "3 días"),
    ("1 week", "1 semana"),
    ("1 month", "1 mes"),
    ("3 months", "3 meses"),
    ("{} days", "{} días"),
    ("What others see", "Lo que ven los demás"),
    ("Read receipts", "Confirmaciones de lectura"),
    ("Typing and recording", "Escribiendo y grabando"),
    ("That I listened to a voice message", "Que escuché un mensaje de voz"),
    ("Notifications", "Notificaciones"),
    ("Notify new messages", "Avisar de mensajes nuevos"),
    ("Show the message text", "Mostrar el texto del mensaje"),
    ("Not sent. Tap to retry", "No enviado. Toca para reintentar"),
    ("Send as an audio file", "Enviar como archivo de audio"),
    ("Edit", "Editar"),
    ("Editing", "Editando"),
    ("Delete for everyone", "Borrar para todos"),
    ("Delete for me", "Borrar para mí"),
    ("This network cannot edit messages", "Esta red no permite editar mensajes"),
    ("This network cannot delete messages for everyone", "Esta red no permite borrar mensajes para todos"),
    ("Forward", "Reenviar"),
    ("Forward to…", "Reenviar a…"),
    ("Could not forward: the file is no longer available", "No se pudo reenviar: el archivo ya no está disponible"),
    ("{} is recording a voice message…", "{} está grabando un mensaje de voz…"),
    ("{} are recording voice messages…", "{} están grabando mensajes de voz…"),
    ("Add a caption…", "Añade un comentario…"),
    ("Send as a file", "Enviar como archivo"),
    ("Send as a voice message", "Enviar como mensaje de voz"),
    ("Needs ffmpeg or gstreamer1.0-tools", "Necesita ffmpeg o gstreamer1.0-tools"),
    ("Photos and videos", "Fotos y vídeos"),
    ("Voice and audio", "Voz y audio"),
    ("Keep the media of this conversation", "Conservar los archivos de esta conversación"),
    ("Search in this chat", "Buscar en este chat"),
    ("No results", "Sin resultados"),
    ("That message is too far back to show here", "Ese mensaje queda demasiado atrás para mostrarlo aquí"),
    ("Turn the sound on", "Activar el sonido"),
    ("Turn the sound off", "Quitar el sonido"),
    ("This network cannot store a mute", "Esta red no puede guardar el silencio"),
    ("This network cannot pin chats from here", "Esta red no permite fijar chats desde aquí"),
    ("This network cannot archive chats from here", "Esta red no permite archivar chats desde aquí"),
    ("This network cannot delete chats from here", "Esta red no permite borrar chats desde aquí"),
    ("This network cannot start a chat from here", "Esta red no permite iniciar un chat desde aquí"),
    ("This network cannot create groups from here", "Esta red no permite crear grupos desde aquí"),
    ("Not supported by this service", "Este servicio no lo admite"),
    ("Not supported in this chat", "No se admite en este chat"),
    ("Not supported by this account", "Esta cuenta no lo admite"),
    ("No account of that network is connected", "No hay ninguna cuenta de esa red conectada"),
    ("The account is paused", "La cuenta está en pausa"),
    ("The file is no longer available", "El archivo ya no está disponible"),
    ("The network asks to wait {}", "La red pide esperar {}"),
    ("Telegram asks to wait {} before trying again", "Telegram pide esperar {} antes de volver a intentarlo"),
    ("1 second", "1 segundo"),
    ("{} seconds", "{} segundos"),
    ("1 minute", "1 minuto"),
    ("{} minutes", "{} minutos"),
    ("1 hour", "1 hora"),
    ("{} hours", "{} horas"),
    ("Voice message from {}", "Mensaje de voz de {}"),
    ("Busy", "Comunica"),
    ("No answer", "No contesta"),
    ("Declined", "Rechazada"),
    ("The call failed", "La llamada falló"),
    ("Answered on another device", "Respondida en otro dispositivo"),
    ("Could not use the microphone or the speaker", "No se pudo usar el micrófono o el altavoz"),
    ("Waiting for connection", "Esperando conexión"),
    ("Sends in {}", "Se envía en {}"),
    ("Sends at {}", "Se envía a las {}"),
    ("Size", "Tamaño"),
    ("Received", "Recibido"),
    ("Details", "Detalles"),
    ("Message not loaded", "Mensaje no cargado"),
    ("Drop to send to {}", "Suelta para enviar a {}"),
    ("Sending", "Enviando"),
    ("Sent", "Enviado"),
    ("Delivered", "Entregado"),
    ("Read", "Leído"),
    ("More reactions", "Más reacciones"),
    ("All", "Todos"),
    ("Unread", "Sin leer"),
    ("via {}", "por {}"),
    ("No unread chats", "No hay chats sin leer"),
    ("No unread chats in {}", "No hay chats sin leer en {}"),
    ("No groups", "No hay grupos"),
    ("No groups in {}", "No hay grupos en {}"),
    ("No unread groups", "No hay grupos sin leer"),
    ("No unread groups in {}", "No hay grupos sin leer en {}"),
    ("Show all", "Ver todos"),
    ("Confluence is not running", "Confluence no está en marcha"),
    ("offline", "sin conexión"),
    ("Chat list", "Lista de chats"),
    ("Network mark", "Marca de la red"),
    ("Badge", "Insignia"),
    ("Coloured edge", "Borde de color"),
    ("Custom emoji", "Emoji personalizado"),
    ("General", "General"),
    ("Background", "Segundo plano"),
    ("Stay connected with the window closed", "Seguir conectado con la ventana cerrada"),
    ("Needed to be notified of new messages", "Necesario para avisar de mensajes nuevos"),
    ("Start when the session starts", "Iniciar al abrir la sesión"),
    ("Needs \"Stay connected with the window closed\"", "Requiere «Seguir conectado con la ventana cerrada»"),
    ("Only while the window is open", "Solo con la ventana abierta"),
    ("Message notifications are off", "Las notificaciones de mensajes están desactivadas"),
    ("Sound and vibration", "Sonido y vibración"),
    (
        "For messages. Calls ring unless \"Incoming calls\" is off",
        "Para mensajes. Las llamadas suenan salvo que «Llamadas entrantes» esté desactivado",
    ),
    ("Every message", "Todos los mensajes"),
    ("Only mentions and replies", "Solo menciones y respuestas"),
    ("No group", "Ninguno"),
    ("Incoming calls", "Llamadas entrantes"),
    ("Online while I use Confluence", "En línea mientras uso Confluence"),
    (
        "When off, WhatsApp may also stop telling you when others are typing",
        "Si se desactiva, WhatsApp puede dejar de avisarte cuando otros escriben",
    ),
    ("Telegram's terms ask apps to send them", "Las condiciones de Telegram piden a las aplicaciones que las envíen"),
    ("Telegram's terms ask apps to show it", "Las condiciones de Telegram piden a las aplicaciones que lo muestren"),
    ("Bring in my stickers from each network", "Traer mis stickers de cada red"),
    ("Favourites, recent ones and packs of your accounts", "Favoritos, recientes y paquetes de tus cuentas"),
    ("On", "Activadas"),
    ("Wi-Fi: {} · mobile data: {}", "Wi-Fi: {} · datos móviles: {}"),
    ("1 account", "1 cuenta"),
    ("{} accounts", "{} cuentas"),
    ("1 needs attention", "1 necesita atención"),
    ("{} need attention", "{} necesitan atención"),
    ("By conversation", "Por conversación"),
    ("Delete the files of this conversation", "Borrar los archivos de esta conversación"),
    ("Delete the files of this conversation?", "¿Borrar los archivos de esta conversación?"),
    ("Show all conversations", "Ver todas las conversaciones"),
    ("Networks", "Redes"),
    ("Connected", "Conectada"),
    ("Paused", "En pausa"),
    ("Error", "Error"),
    ("Reconnect", "Reconectar"),
    ("Link again", "Volver a vincular"),
    ("Remove account", "Quitar la cuenta"),
    ("Switch camera", "Cambiar de cámara"),
    ("Rotate picture", "Girar imagen"),
    ("Could not start that camera", "No se pudo iniciar esa cámara"),
    ("No camera found", "No se encontró ninguna cámara"),
    ("Calls", "Llamadas"),
    ("Camera for video calls", "Cámara para videollamadas"),
    ("Last used", "La última usada"),
    ("{} (not connected)", "{} (no conectada)"),
    ("Turn the microphone on", "Activar el micrófono"),
    ("Speaker", "Altavoz"),
    ("Call again", "Volver a llamar"),
    ("Reconnecting…", "Reconectando…"),
    ("Call with {} · {}", "Llamada con {} · {}"),
    ("In the archive", "Archivado"),
    ("Unpin", "Desfijar"),
    ("Unarchive", "Desarchivar"),
    ("Mark as unread", "Marcar como no leído"),
    ("Mark as read", "Marcar como leído"),
    ("Pin", "Fijar"),
    ("Unmute", "Quitar el silencio"),
    ("8 hours", "8 horas"),
    ("Always", "Siempre"),
    ("Archive", "Archivar"),
    ("Clear chat", "Vaciar el chat"),
    ("Clear on this device", "Vaciar en este dispositivo"),
    ("Block", "Bloquear"),
    ("Unblock", "Desbloquear"),
    ("Leave", "Salir"),
    ("Delete and leave", "Borrar y salir"),
    ("Delete chat", "Borrar el chat"),
    ("Delete group for everyone", "Borrar el grupo para todos"),
    ("Clear this chat?", "¿Vaciar este chat?"),
    ("The messages are removed from {} on all your devices.", "Los mensajes se quitan de {} en todos tus dispositivos."),
    ("The messages are removed from this device only. {} keeps them.", "Los mensajes se quitan solo de este dispositivo. {} los conserva."),
    ("Also for {}", "También para {}"),
    ("Leave {}?", "¿Salir de {}?"),
    ("You will leave the group.", "Saldrás del grupo."),
    ("It stays in your list.", "Seguirá en tu lista."),
    ("Delete and leave {}?", "¿Borrar y salir de {}?"),
    ("It will be removed from your list on all your devices.", "Se quitará de tu lista en todos tus dispositivos."),
    ("Delete this chat?", "¿Borrar este chat?"),
    ("It leaves your chat list on {} too. The other side keeps their copy.", "También sale de tu lista de chats en {}. La otra parte conserva su copia."),
    ("It is deleted for {} too.", "También se borra para {}."),
    ("Delete {} for everyone?", "¿Borrar {} para todos?"),
    ("The group and its messages are deleted for every member. This cannot be undone.", "El grupo y sus mensajes se borran para todos los miembros. No se puede deshacer."),
    ("Block {}?", "¿Bloquear a {}?"),
    ("They will not be able to call you or write to you on {}.", "No podrá llamarte ni escribirte en {}."),
    ("Archived", "Archivados"),
    ("Compact list", "Lista compacta"),
    ("New conversation", "Conversación nueva"),
    ("Type a name, a number or an address", "Escribe un nombre, un número o una dirección"),
    ("New group", "Nuevo grupo"),
    ("Group name", "Nombre del grupo"),
    ("Create", "Crear"),
    ("Add at least one person", "Añade al menos a una persona"),
    ("Album, {} items", "Álbum, {} elementos"),
    ("{} members", "{} miembros"),
    ("1 member", "1 miembro"),
    ("online", "en línea"),
    ("last seen {}", "últ. vez {}"),
    ("Draft:", "Borrador:"),
    ("Unread messages", "Mensajes sin leer"),
    ("Go to the newest messages", "Ir a los mensajes más recientes"),
    ("Could not load. Try again", "No se pudo cargar. Reintentar"),
    ("This is where the chat begins", "Aquí empieza el chat"),
    ("Choose a chat to start", "Elige un chat para empezar"),
    ("Ctrl+K to search", "Ctrl+K para buscar"),
    ("No messages yet. Say hello!", "Aún no hay mensajes. ¡Saluda!"),
    ("Topic", "Tema"),
    ("Number", "Número"),
    ("Members", "Miembros"),
    ("Search members", "Buscar miembros"),
    ("Showing {} of {} members", "Se muestran {} de {} miembros"),
    ("Owner", "Propietario"),
    ("Admin", "Administrador"),
    ("Make admin", "Hacer administrador"),
    ("Remove as admin", "Quitar como administrador"),
    ("Add members", "Añadir miembros"),
    ("{} can only be invited", "A {} solo se le puede invitar"),
    ("Send invitation", "Enviar invitación"),
    ("Remove from the group", "Sacar del grupo"),
    ("Remove {} from the group?", "¿Sacar a {} del grupo?"),
    ("Rename", "Cambiar el nombre"),
    ("Describe", "Cambiar la descripción"),
    ("Links", "Enlaces"),
    ("You left this group", "Saliste de este grupo"),
    ("Could not open the link", "No se pudo abrir el enlace"),
    ("What do you want to add?", "¿Qué quieres añadir?"),
    ("%-d %B %Y", "%-d de %B de %Y"),
    ("Preview links", "Vista previa de enlaces"),
    ("The site learns that the link was opened", "El sitio se entera de que se abrió el enlace"),
    ("%-d %B", "%-d de %B"),
    ("Pattern", "Motivo"),
    ("No pattern", "Ninguno"),
    ("Dots", "Puntos"),
    ("Doodles", "Dibujos"),
    ("Not used with a background picture", "No se usa con una imagen de fondo"),
    ("Bubble tails", "Colas de las burbujas"),
    ("Corner", "Esquina"),
    ("Drawn", "Dibujada"),
    ("Time on each message", "Hora en cada mensaje"),
    ("Solid", "Sólido"),
    // Writing, recording and how it looks
    ("Slide up to lock", "Desliza hacia arriba para bloquear"),
    ("Slide to cancel", "Desliza para cancelar"),
    ("Recording cancelled", "Grabación cancelada"),
    ("Pause recording", "Pausar la grabación"),
    ("Resume recording", "Seguir grabando"),
    ("Listen before sending", "Escuchar antes de enviar"),
    ("Writing", "Escritura"),
    ("Enter sends the message", "Intro envía el mensaje"),
    ("Automatic", "Automático"),
    ("Emoji", "Emoji"),
    ("Smileys", "Caritas"),
    ("People", "Personas"),
    ("Animals and nature", "Animales y naturaleza"),
    ("Food and drink", "Comida y bebida"),
    ("Travel and places", "Viajes y lugares"),
    ("Activities", "Actividades"),
    ("Objects", "Objetos"),
    ("Symbols", "Símbolos"),
    ("Flags", "Banderas"),
    ("Dim the picture", "Oscurecer la imagen"),
    ("Needs a background picture", "Requiere una imagen de fondo"),
    ("Restore everything", "Restablecer todo"),
    ("Are you coming on Saturday?", "¿Vienes el sábado?"),
    ("Yes! What should I bring?", "¡Sí! ¿Qué llevo?"),
    ("Cake!", "¡Tarta!"),
    ("Restore the look to its defaults?", "¿Restablecer la apariencia a sus valores iniciales?"),
    ("By pack", "Por paquete"),
    ("By folder", "Por carpeta"),
    ("All together", "Todos juntos"),
    ("Group the stickers", "Agrupar los stickers"),
    ("Loose stickers", "Stickers sueltos"),
    ("Installed", "Instalados"),
    ("My packs", "Mis paquetes"),
    ("Masks", "Máscaras"),
    ("Imported", "Importados"),
    ("Remove this pack from your {} account?", "¿Quitar este paquete de tu cuenta de {}?"),
    ("Remove {} packs from your {} account?", "¿Quitar {} paquetes de tu cuenta de {}?"),
    ("Removed from {}", "Quitado de {}"),
    ("{} on {}: installed", "{} en {}: instalado"),
    ("{} on {}: copy", "{} en {}: copia"),
    ("{} on {}: not there", "{} en {}: no está"),
    ("{} on {}: taken out", "{} en {}: quitado"),
    ("{} on {}: copying…", "{} en {}: copiando…"),
    ("{} on {}: not possible", "{} en {}: no es posible"),
    ("{} on {}: a part of it", "{} en {}: una parte"),
    ("{} of {} stickers", "{} de {} stickers"),
    ("Move to folder…", "Mover a una carpeta…"),
    ("New folder…", "Carpeta nueva…"),
    ("New folder", "Nueva carpeta"),
    ("Name of the folder", "Nombre de la carpeta"),
    ("Rename the folder", "Cambiar el nombre de la carpeta"),
    ("No folder", "Sin carpeta"),
    ("Copy link", "Copiar enlace"),
    ("Select all of this pack", "Seleccionar todo el paquete"),
    ("Rename…", "Cambiar nombre…"),
    ("Delete folder", "Borrar la carpeta"),
    ("Delete this folder?", "¿Borrar esta carpeta?"),
    ("The packs go back to their own folder", "Los paquetes vuelven a su carpeta"),
    ("Could not download. Tap to try again", "No se pudo descargar. Toca para reintentar"),
    ("Save in…", "Guardar en…"),
    ("Undo", "Deshacer"),
    ("Favourite", "Favorito"),
    ("Link copied", "Enlace copiado"),
    ("Select", "Seleccionar"),
    ("{} is missing 1 sticker", "A {} le falta 1 sticker"),
    ("{} is missing {} stickers", "A {} le faltan {} stickers"),
    ("Some copies are still to be removed", "Quedan copias por quitar"),
    ("Delete the sticker?", "¿Borrar el sticker?"),
    // Linking an account, the keys of a desktop, and what went wrong
    ("All your chats, together", "Todos tus chats, juntos"),
    ("WhatsApp, Telegram, Matrix and Beeper in one place, with the same stickers.", "WhatsApp, Telegram, Matrix y Beeper en un solo lugar, con los mismos stickers."),
    ("Nothing found for “{}”", "Nada coincide con «{}»"),
    ("Do you have another device?", "¿Tienes otro dispositivo?"),
    ("Example: +34 612 345 678", "Ejemplo: +34 612 345 678"),
    ("Copy code", "Copiar código"),
    ("Use another method", "Usar otro método"),
    ("Bringing your chats…", "Trayendo tus chats…"),
    ("Open WhatsApp on your phone", "Abre WhatsApp en tu teléfono"),
    ("Tap Linked devices, then Link a device", "Toca Dispositivos vinculados y luego Vincular un dispositivo"),
    ("Point your phone at this code", "Apunta tu teléfono a este código"),
    ("Tap Linked devices, Link a device, and Link with phone number", "Toca Dispositivos vinculados, Vincular un dispositivo y Vincular con el número de teléfono"),
    ("Type this code", "Escribe este código"),
    ("Paste the code where WhatsApp asks for it", "Pega el código donde WhatsApp lo pide"),
    ("Wait here until it is linked", "Espera aquí hasta que se vincule"),
    ("Open Telegram on your phone", "Abre Telegram en tu teléfono"),
    ("Tap Settings, Devices, then Link desktop device", "Toca Ajustes, Dispositivos y luego Vincular dispositivo de escritorio"),
    ("Type your number with its country code", "Escribe tu número con el prefijo del país"),
    ("Type the code Telegram sends you", "Escribe el código que Telegram te envía"),
    ("If you use two-step verification, type your password", "Si usas verificación en dos pasos, escribe tu contraseña"),
    ("Type the e-mail of your Beeper account", "Escribe el correo de tu cuenta de Beeper"),
    ("Type the code Beeper sends to it", "Escribe el código que Beeper te envía"),
    ("Type your recovery key to read old messages", "Escribe tu clave de recuperación para leer mensajes anteriores"),
    ("Choose your server", "Elige tu servidor"),
    ("Type your user name and password", "Escribe tu usuario y tu contraseña"),
    ("Come back here", "Vuelve aquí"),
    ("Code valid for {}", "Código válido durante {}"),
    ("The code has expired", "El código caducó"),
    ("Keyboard shortcuts", "Atajos de teclado"),
    ("Search chats", "Buscar chats"),
    ("Next chat", "Chat siguiente"),
    ("Previous chat", "Chat anterior"),
    ("Edit the last message", "Editar el último mensaje"),
    ("Switch tab", "Cambiar de pestaña"),
    ("Close the page or the panel", "Cerrar la página o el panel"),
    ("no connection", "sin conexión"),
    ("Problem with {}", "Problema con {}"),
    ("Could not start the call", "No se pudo iniciar la llamada"),
    ("Could not change the call", "No se pudo cambiar la llamada"),
    ("Could not end the call", "No se pudo terminar la llamada"),
    ("Could not load the list", "No se pudo cargar la lista"),
    ("Could not delete the file", "No se pudo borrar el archivo"),
    ("Could not free the space", "No se pudo liberar el espacio"),
    ("Could not forward the message", "No se pudo reenviar el mensaje"),
    ("Could not change the chat", "No se pudo cambiar el chat"),
    ("Could not open the chat", "No se pudo abrir el chat"),
    ("Could not create the group", "No se pudo crear el grupo"),
    ("Could not add the person", "No se pudo añadir a la persona"),
    ("Could not send the invitation", "No se pudo enviar la invitación"),
    ("Could not remove the account", "No se pudo quitar la cuenta"),
    ("Could not connect the account", "No se pudo conectar la cuenta"),
    ("Could not unlock the messages", "No se pudieron desbloquear los mensajes"),
    ("Could not load the stickers", "No se pudieron cargar los stickers"),
    ("Could not change the stickers", "No se pudieron cambiar los stickers"),
    ("Could not create the folder", "No se pudo crear la carpeta"),
    ("Could not search", "No se pudo buscar"),
    ("Could not react", "No se pudo reaccionar"),
    ("Could not send the message", "No se pudo enviar el mensaje"),
    ("Could not change the message", "No se pudo cambiar el mensaje"),
    ("Could not delete the message", "No se pudo borrar el mensaje"),
    ("Could not load the messages", "No se pudieron cargar los mensajes"),
    ("React", "Reaccionar"),
    ("Your answer", "Tu respuesta"),
    // Why the service or a network did not do something, and what linking asks for
    ("Could not save the message", "No se pudo guardar el mensaje"),
    ("This is not a valid setting", "Este ajuste no es válido"),
    ("The request ended without an answer", "La petición terminó sin respuesta"),
    ("The message has no file", "El mensaje no tiene ningún archivo"),
    ("This file cannot be deleted from here", "Este archivo no se puede borrar desde aquí"),
    ("no such message", "Ese mensaje no existe"),
    ("no such chat", "Esa conversación no existe"),
    ("the sticker could not be downloaded", "No se pudo descargar el sticker"),
    ("The sender does not allow forwarding this", "Quien lo envió no permite reenviarlo"),
    ("Nothing here can be forwarded", "Nada de esto se puede reenviar"),
    ("Only a message that was not sent can be sent again", "Solo se puede volver a enviar un mensaje que no se envió"),
    ("Only your own text messages can be edited", "Solo se pueden editar tus propios mensajes de texto"),
    ("It is being sent right now", "Se está enviando ahora mismo"),
    ("the demo lost the answer of its network", "La demostración perdió la respuesta de su red"),
    ("Bad request", "Petición no válida"),
    ("It was reported, but blocking or leaving failed", "Se reportó, pero no se pudo bloquear o salir"),
    ("You are no longer in this chat", "Ya no estás en este chat"),
    ("You blocked this contact", "Bloqueaste a este contacto"),
    ("You cannot send messages here", "No puedes enviar mensajes aquí"),
    ("Only an administrator can do that", "Solo un administrador puede hacer eso"),
    ("This person is in too many groups and channels", "Esta persona está en demasiados grupos y canales"),
    ("Enter your phone number with its country code", "Escribe tu número de teléfono con el prefijo del país"),
    ("Enter the address of your server", "Escribe la dirección de tu servidor"),
    ("Enter your password", "Escribe tu contraseña"),
    ("the demo does not link a number that ends in 0", "La demostración no vincula un número que termina en 0"),
    ("No connection", "Sin conexión"),
    ("The network did not confirm it. It may have arrived", "La red no lo confirmó. Puede que haya llegado"),
    ("The network asks to wait before sending more", "La red pide esperar antes de enviar más"),
    ("This group has slow mode", "Este grupo tiene el modo lento"),
    ("The bridge is not connected", "El puente no está conectado"),
    ("Could not encrypt it for every device", "No se pudo cifrar para todos los dispositivos"),
    ("The file could not be uploaded", "No se pudo subir el archivo"),
    ("This kind of message is not allowed here", "Este tipo de mensaje no se permite aquí"),
    ("The other side does not accept this message", "La otra persona no acepta este mensaje"),
    ("This chat no longer exists", "Este chat ya no existe"),
    ("The text is too long", "El texto es demasiado largo"),
    ("The file is too large for this network", "El archivo es demasiado grande para esta red"),
    ("The network did not accept this file as media", "La red no aceptó este archivo como multimedia"),
    ("The file is no longer on this device", "El archivo ya no está en este dispositivo"),
    ("This needs a paid plan of the network", "Esto requiere un plan de pago de la red"),
    ("The bridge refused the message", "El puente rechazó el mensaje"),
    ("Not sent after a day of trying", "No se envió tras un día de intentos"),
    ("This kind of message is not allowed in this chat", "Este tipo de mensaje no se permite en este chat"),
    ("Replies are not supported in this chat", "En este chat no se puede responder a un mensaje"),
    ("Scheduling is not supported in this chat", "En este chat no se pueden programar mensajes"),
    ("That time has passed", "Esa hora ya pasó"),
    ("That time is too soon", "Esa hora es demasiado pronto"),
    ("That time is too far away", "Esa hora es demasiado lejana"),
    ("This kind of message cannot be scheduled here", "Este tipo de mensaje no se puede programar aquí"),
    ("This poll cannot have that here", "La encuesta no puede tener eso aquí"),
    ("The caption is too long", "El texto que acompaña es demasiado largo"),
    ("This message was already sent", "Este mensaje ya se envió"),
    ("Only administrators can write here", "Solo los administradores pueden escribir aquí"),
    ("You cannot write here", "No puedes escribir aquí"),
    ("This topic is closed", "Este tema está cerrado"),
    ("Start the bot first", "Inicia primero el bot"),
    ("Accept the request first", "Acepta primero la solicitud"),
    (
        "To send and receive new messages in this chat, use your primary phone.",
        "Para enviar y recibir mensajes nuevos en este chat, usa tu teléfono principal.",
    ),
    ("The limit of pinned chats is reached", "Se alcanzó el límite de chats fijados"),
    ("Bad cursor", "Posición no válida"),
    ("bad frame: {}", "petición ilegible: {}"),
    ("no such sticker", "Ese sticker no existe"),
    ("that message is not a sticker", "Ese mensaje no es un sticker"),
    ("the sticker could not be saved", "No se pudo guardar el sticker"),
    ("the sticker is too large", "El sticker es demasiado grande"),
    ("not a picture", "No es una imagen"),
    ("not a sticker pack", "No es un paquete de stickers"),
    ("no such pack", "Ese paquete no existe"),
    ("no such folder", "Esa carpeta no existe"),
    ("A folder needs a name", "La carpeta necesita un nombre"),
    ("Bringing in stickers is turned off", "Traer stickers está desactivado"),
    (
        "Its stickers are not here, and no account that has them is connected",
        "Sus stickers no están aquí y ninguna cuenta que los tenga está conectada",
    ),
    (
        "Packs of emoji and masks can only be used on their own network",
        "Los paquetes de emojis y de máscaras solo se pueden usar en su propia red",
    ),
    ("The file cannot be read", "No se puede leer el archivo"),
    ("The file cannot be written", "No se puede escribir el archivo"),
    ("The network asks to wait 1 second", "La red pide esperar 1 segundo"),
    ("The network asks to wait {} seconds", "La red pide esperar {} segundos"),
    ("The network asks to wait {} minutes", "La red pide esperar {} minutos"),
    ("The network asks to wait {} hours", "La red pide esperar {} horas"),
    ("The phone has been offline for 14 days", "El teléfono lleva 14 días sin conexión"),
    ("an album of nothing", "un álbum vacío"),
    ("nothing to download", "no hay nada que descargar"),
    ("not supported here", "aquí no se puede"),
    ("this account needs no verification", "esta cuenta no necesita verificación"),
    ("this is not supported here", "esto no se admite aquí"),
    ("this kind of message is not supported here", "este tipo de mensaje no se admite aquí"),
    ("this part of the file is not supported here", "esta parte del archivo no se admite aquí"),
    ("this list is not supported here", "esta lista no se admite aquí"),
    ("this page is not supported here", "esta página no se admite aquí"),
    ("adding options is not supported here", "aquí no se pueden añadir opciones"),
    ("adding to checklists is not supported here", "aquí no se puede añadir a las listas de tareas"),
    ("administration is not supported here", "aquí no se puede administrar"),
    ("assigning chats is not supported here", "aquí no se pueden asignar chats"),
    ("blocking is not supported here", "aquí no se puede bloquear"),
    ("boosts are not supported here", "aquí no se admiten impulsos"),
    ("buttons are not supported here", "aquí no se admiten botones"),
    ("call links are not supported here", "aquí no se admiten enlaces de llamada"),
    ("call routes are not supported here", "aquí no se puede elegir la salida de la llamada"),
    ("calls are not supported here", "aquí no se admiten llamadas"),
    ("catalogues are not supported here", "aquí no se admiten catálogos"),
    ("changing events is not supported here", "aquí no se pueden cambiar eventos"),
    ("changing stories is not supported here", "aquí no se pueden cambiar historias"),
    ("chat backgrounds are not supported here", "aquí no se admiten fondos de chat"),
    ("chat information is not supported here", "aquí no hay información del chat"),
    ("checklists are not supported here", "aquí no se admiten listas de tareas"),
    ("clearing a chat is not supported here", "aquí no se puede vaciar un chat"),
    ("connecting a network is not supported here", "aquí no se puede conectar una red"),
    ("copying sticker packs is not supported here", "aquí no se pueden copiar paquetes de stickers"),
    ("creating chats is not supported here", "aquí no se pueden crear chats"),
    ("deleting a chat for everyone is not supported here", "aquí no se puede eliminar un chat para todos"),
    ("deleting for oneself is not supported here", "aquí no se puede eliminar solo para ti"),
    ("deleting stories is not supported here", "aquí no se pueden eliminar historias"),
    ("disconnecting a network is not supported here", "aquí no se puede desconectar una red"),
    ("drafts are not supported here", "aquí no se admiten borradores"),
    ("effects are not supported here", "aquí no se admiten efectos"),
    ("events are not supported here", "aquí no se admiten eventos"),
    ("folders are not supported here", "aquí no se admiten carpetas"),
    ("forwarding is not supported here", "aquí no se puede reenviar"),
    ("GIFs are not supported here", "aquí no se admiten GIF"),
    ("history around a message is not supported here", "aquí no se puede cargar lo que rodea a un mensaje"),
    ("importing history is not supported here", "aquí no se puede importar el historial"),
    ("inline bots are not supported here", "aquí no se admiten bots en línea"),
    ("invitations are not supported here", "aquí no se admiten invitaciones"),
    ("joining is not supported here", "aquí no se puede entrar"),
    ("keeping messages is not supported here", "aquí no se pueden conservar mensajes"),
    ("keeping stories is not supported here", "aquí no se pueden conservar historias"),
    ("leaving a chat is not supported here", "aquí no se puede salir de un chat"),
    ("live location is not supported here", "aquí no se admite la ubicación en tiempo real"),
    ("locking chats is not supported here", "aquí no se pueden proteger chats"),
    ("marking as unread is not supported here", "aquí no se puede marcar como no leído"),
    ("member lists are not supported here", "aquí no se admiten listas de miembros"),
    ("message addresses are not supported here", "aquí los mensajes no tienen dirección"),
    ("message information is not supported here", "aquí no hay información del mensaje"),
    ("muting mentions of everybody is not supported here", "aquí no se pueden silenciar las menciones a todos"),
    ("muting stories is not supported here", "aquí no se pueden silenciar historias"),
    ("notification sounds are not supported here", "aquí no se admiten sonidos de notificación"),
    ("older pictures are not supported here", "aquí no hay fotos anteriores"),
    ("ordering packs is not supported here", "aquí no se pueden ordenar los paquetes"),
    ("ordering pinned chats is not supported here", "aquí no se pueden ordenar los chats fijados"),
    ("orders are not supported here", "aquí no se admiten pedidos"),
    ("origins are not supported here", "aquí no se admiten procedencias"),
    ("pinning messages is not supported here", "aquí no se pueden fijar mensajes"),
    ("polls are not supported here", "aquí no se admiten encuestas"),
    ("posting stories is not supported here", "aquí no se pueden publicar historias"),
    ("putting packs away is not supported here", "aquí no se pueden archivar paquetes"),
    ("quick replies are not supported here", "aquí no se admiten respuestas rápidas"),
    ("reactions are not supported here", "aquí no se admiten reacciones"),
    ("reactions to stories are not supported here", "aquí no se puede reaccionar a las historias"),
    ("reading pages is not supported here", "aquí no se pueden leer páginas"),
    ("recovery is not supported here", "aquí no se admite la recuperación"),
    ("removing contacts is not supported here", "aquí no se pueden quitar contactos"),
    ("removing options is not supported here", "aquí no se pueden quitar opciones"),
    ("reporting is not supported here", "aquí no se puede reportar"),
    ("saving contacts is not supported here", "aquí no se pueden guardar contactos"),
    ("saving GIFs is not supported here", "aquí no se pueden guardar GIF"),
    ("searching packs is not supported here", "aquí no se pueden buscar paquetes"),
    ("searching stickers is not supported here", "aquí no se pueden buscar stickers"),
    ("searching the network is not supported here", "aquí no se puede buscar en la red"),
    ("sending packs is not supported here", "aquí no se pueden enviar paquetes"),
    ("shared folders are not supported here", "aquí no se admiten carpetas compartidas"),
    ("starring is not supported here", "aquí no se pueden destacar mensajes"),
    ("statistics are not supported here", "aquí no hay estadísticas"),
    ("sticker packs are not supported here", "aquí no se admiten paquetes de stickers"),
    ("stickers of a picture are not supported here", "aquí no se pueden ver los stickers de una imagen"),
    ("stories are not supported here", "aquí no se admiten historias"),
    ("transcripts are not supported here", "aquí no se admiten transcripciones"),
    ("translation is not supported here", "aquí no se puede traducir"),
    ("verification is not supported here", "aquí no se admite la verificación"),
    ("viewers are not supported here", "aquí no se puede ver quién lo vio"),
    ("Only your own messages can be edited", "Solo se pueden editar tus propios mensajes"),
    ("Only text messages can be edited", "Solo se pueden editar los mensajes de texto"),
    ("could not edit the message", "no se pudo editar el mensaje"),
    ("could not delete the message", "no se pudo borrar el mensaje"),
    ("could not find a Matrix server with that address", "no se encontró un servidor de Matrix con esa dirección"),
    ("not a Matrix login", "no es un inicio de sesión de Matrix"),
    ("the account has no stored session", "la cuenta no tiene una sesión guardada"),
    ("the stored session is damaged", "la sesión guardada está dañada"),
    ("could not open the account's data", "no se pudieron abrir los datos de la cuenta"),
    ("could not open the account's message index", "no se pudo abrir el índice de mensajes de la cuenta"),
    ("could not restore the session", "no se pudo recuperar la sesión"),
    ("The network refused it", "La red lo rechazó"),
    ("could not mark the chat as read", "no se pudo marcar el chat como leído"),
    ("could not find the message to reply to", "no se encontró el mensaje al que respondes"),
    ("the file is empty", "el archivo está vacío"),
    ("the sticker is not a valid image", "el sticker no es una imagen válida"),
    ("Deleted here, but the network refused it", "Se borró aquí, pero la red lo rechazó"),
    ("could not send the reaction", "no se pudo enviar la reacción"),
    ("could not remove the reaction", "no se pudo quitar la reacción"),
    ("could not find the message on the server", "no se encontró el mensaje en el servidor"),
    ("the file is encrypted and its key is missing", "el archivo está cifrado y falta su clave"),
    ("could not download the file", "no se pudo descargar el archivo"),
    ("the download took too long", "la descarga tardó demasiado"),
    ("the account is not in this chat", "la cuenta no está en este chat"),
    ("could not change the chat", "no se pudo cambiar el chat"),
    ("The server did not accept archiving this chat", "El servidor no aceptó archivar este chat"),
    ("could not close the session on the server", "no se pudo cerrar la sesión en el servidor"),
    ("could not unlock the encrypted history", "no se pudo desbloquear el historial cifrado"),
    ("You were invited to this chat", "Te invitaron a este chat"),
    ("You asked to join", "Pediste unirte"),
    ("The network did not answer in time", "La red no respondió a tiempo"),
    ("The network did not delete this chat for everyone", "La red no borró este chat para todos"),
    ("This network does not allow unblocking from here", "Esta red no permite desbloquear desde aquí"),
    ("This server does not take reports", "Este servidor no admite reportes"),
    ("It can no longer be deleted for everyone", "Ya no se puede borrar para todos"),
    ("It can no longer be edited", "Ya no se puede editar"),
    ("This reaction is not allowed here", "Esa reacción no se permite aquí"),
    ("You cannot do this in this chat", "No puedes hacer eso en este chat"),
    ("This person cannot be added here", "No se puede añadir a esta persona aquí"),
    ("Only people of the same network can be added here", "Aquí solo se puede añadir a gente de la misma red"),
    ("Ownership cannot be handed over here", "Aquí no se puede ceder la propiedad"),
    ("This network has no temporary bans", "Esta red no tiene vetos temporales"),
    ("This address cannot be revoked", "Esta dirección no se puede anular"),
    ("This time is not offered here", "Ese tiempo no está disponible aquí"),
    ("That name is taken", "Ese nombre ya está en uso"),
    ("This picture cannot be used", "Esta imagen no se puede usar"),
    ("A group cannot mix networks", "Un grupo no puede mezclar redes"),
    ("Some people could not be added", "No se pudo añadir a algunas personas"),
    ("This address leads nowhere", "Esta dirección no lleva a ninguna parte"),
    ("You need an invitation", "Necesitas una invitación"),
    ("You are not in this chat", "No estás en este chat"),
    ("There is no chat with this person yet", "Aún no hay un chat con esta persona"),
    ("This call has ended", "Esta llamada ya terminó"),
    ("This pack cannot be found", "No se encuentra este paquete"),
    ("This account cannot keep packs of its own", "Esta cuenta no puede guardar paquetes propios"),
    ("The sticker pack could not be changed", "No se pudo cambiar el paquete de stickers"),
    ("Telegram refused the connection: {}", "Telegram rechazó la conexión: {}"),
    ("opening the Telegram session", "al abrir la sesión de Telegram"),
    ("stored server address", "dirección guardada del servidor"),
    (
        "Telegram did not confirm the logout, end the session under Devices on the phone",
        "Telegram no confirmó el cierre de sesión; ciérrala en Dispositivos, en el teléfono",
    ),
    ("Telegram asks to wait 1 second before trying again", "Telegram pide esperar 1 segundo antes de volver a intentarlo"),
    ("Telegram asks to wait 1 minute before trying again", "Telegram pide esperar 1 minuto antes de volver a intentarlo"),
    ("Telegram asks to wait 1 hour before trying again", "Telegram pide esperar 1 hora antes de volver a intentarlo"),
    ("this group is in slow mode, wait 1 second", "este grupo está en modo lento, espera 1 segundo"),
    ("this group is in slow mode, wait 1 minute", "este grupo está en modo lento, espera 1 minuto"),
    ("this group is in slow mode, wait 1 hour", "este grupo está en modo lento, espera 1 hora"),
    (
        "Telegram limited this account: for now it can only write to people who have its number",
        "Telegram limitó esta cuenta: por ahora solo puede escribir a quien tiene su número",
    ),
    ("Only administrators can write in this chat", "Solo los administradores pueden escribir en este chat"),
    ("This person does not accept voice messages", "Esta persona no acepta mensajes de voz"),
    ("This person only accepts paid messages", "Esta persona solo acepta mensajes de pago"),
    ("This chat does not allow photos", "Este chat no permite fotos"),
    ("This chat does not allow videos", "Este chat no permite videos"),
    ("This chat does not allow files", "Este chat no permite archivos"),
    ("This chat does not allow audio", "Este chat no permite audio"),
    ("This chat does not allow voice messages", "Este chat no permite mensajes de voz"),
    ("This chat does not allow round videos", "Este chat no permite videos redondos"),
    ("This chat does not allow stickers", "Este chat no permite stickers"),
    ("This chat does not allow GIFs", "Este chat no permite GIF"),
    ("This chat does not allow polls", "Este chat no permite encuestas"),
    ("This chat does not allow games", "Este chat no permite juegos"),
    ("This chat does not allow results of bots", "Este chat no permite resultados de bots"),
    ("This chat does not allow media of any kind", "Este chat no permite multimedia de ningún tipo"),
    ("This chat does not allow that reaction", "Este chat no permite esa reacción"),
    ("In this chat a message can only be deleted for everyone", "En este chat un mensaje solo se puede borrar para todos"),
    ("Telegram no longer lets this message be deleted for everyone", "Telegram ya no permite borrar este mensaje para todos"),
    ("This message can no longer be edited", "Este mensaje ya no se puede editar"),
    ("A message cannot be empty; delete it instead", "Un mensaje no puede quedar vacío; bórralo"),
    ("These messages are gone", "Estos mensajes ya no están"),
    ("This message cannot be pinned here", "Este mensaje no se puede fijar aquí"),
    ("This cannot be sent as view once here", "Aquí no se puede enviar para ver una sola vez"),
    ("This chat does not allow forwarding", "Este chat no permite reenviar"),
    ("Telegram did not accept this", "Telegram no aceptó esto"),
    ("Telegram has no way to take this request back", "Telegram no permite retirar esta solicitud"),
    ("A shared folder has no rules", "Una carpeta compartida no tiene reglas"),
    ("A folder needs a chat or a kind of chat", "Una carpeta necesita un chat o un tipo de chat"),
    ("This folder cannot hold more chats", "En esta carpeta no caben más chats"),
    ("This folder cannot be deleted from here", "Esta carpeta no se puede borrar desde aquí"),
    ("There is no such folder", "Esa carpeta no existe"),
    ("Not done: Telegram asks to wait", "No se hizo: Telegram pide esperar"),
    ("Telegram limited this account", "Telegram limitó esta cuenta"),
    ("This group is full", "Este grupo está lleno"),
    ("This person was banned here; lift that first", "Esta persona está vetada aquí; quítale antes el veto"),
    ("This person is here already", "Esta persona ya está aquí"),
    (
        "This person was removed but is still banned here; lift the ban so that they can come back",
        "Se sacó a esta persona, pero sigue vetada aquí; levanta el veto para que pueda volver",
    ),
    ("There are too many bots here", "Hay demasiados bots aquí"),
    (
        "This needs a two-step password that is older than a week",
        "Esto requiere una contraseña de dos pasos con más de una semana",
    ),
    (
        "This device was linked too recently for that; try again tomorrow",
        "Este dispositivo se vinculó hace muy poco; prueba mañana",
    ),
    ("You cannot change the rights of this person", "No puedes cambiar los permisos de esta persona"),
    ("There are too many administrators", "Hay demasiados administradores"),
    ("This tag cannot be used", "Esta etiqueta no se puede usar"),
    ("This name is taken", "Este nombre ya está ocupado"),
    ("This name cannot be used", "Este nombre no se puede usar"),
    ("You have too many public groups and channels", "Tienes demasiados grupos y canales públicos"),
    ("This time cannot be chosen here", "Aquí no se puede elegir ese tiempo"),
    ("Only the owner of this group can turn that on", "Solo el dueño de este grupo puede activar eso"),
    ("This message was not removed by the spam filter", "Este mensaje no lo quitó el filtro de spam"),
    ("You are in too many groups and channels", "Estás en demasiados grupos y canales"),
    ("You were banned from this chat", "Te vetaron en este chat"),
    (
        "This chat asks for a step that only the Telegram app can show",
        "Este chat pide un paso que solo muestra la aplicación de Telegram",
    ),
    ("This number is not on Telegram, or its owner hides it", "Este número no está en Telegram, o su dueño lo oculta"),
    ("Only with Telegram Premium", "Solo con Telegram Premium"),
    ("not a Telegram chat: {}", "no es un chat de Telegram: {}"),
    ("not a Telegram message: {}", "no es un mensaje de Telegram: {}"),
    ("not supported for this kind of message", "no se puede con este tipo de mensaje"),
    ("this cannot be done with this chat", "esto no se puede hacer con este chat"),
    ("this chat is not known yet", "este chat todavía no se conoce"),
    ("Telegram did not confirm the message", "Telegram no confirmó el mensaje"),
    (
        "Telegram already has this message, but it could not be found in the chat",
        "Telegram ya tiene este mensaje, pero no se encontró en el chat",
    ),
    ("the file is too large to send", "el archivo es demasiado grande para enviarlo"),
    ("uploading the file", "al subir el archivo"),
    ("the message has no media", "el mensaje no tiene ningún archivo"),
    ("this file cannot be downloaded", "este archivo no se puede descargar"),
    ("the server keeps this file elsewhere", "el servidor guarda este archivo en otro sitio"),
    ("the server sent an empty file", "el servidor envió un archivo vacío"),
    ("not a picture that can become a sticker", "no es una imagen que se pueda convertir en sticker"),
    ("Telegram does not take this file as a sticker", "Telegram no acepta este archivo como sticker"),
    ("the sticker is gone", "el sticker ya no está"),
    ("the sticker is no longer available", "el sticker ya no está disponible"),
    ("a sticker is not a WebP picture", "un sticker no es una imagen WebP"),
    ("the animation is empty", "la animación está vacía"),
    ("the animation cannot be converted", "la animación no se puede convertir"),
    ("Telegram did not return the sticker pack", "Telegram no devolvió el paquete de stickers"),
    ("the sticker pack is empty", "el paquete de stickers está vacío"),
    ("there is no room for more sticker packs", "no caben más paquetes de stickers"),
    ("Telegram did not take a name for the sticker pack", "Telegram no aceptó ningún nombre para el paquete de stickers"),
    ("This pack no longer exists", "Este paquete ya no existe"),
    ("Telegram did not accept this pack", "Telegram no aceptó este paquete"),
    ("Only sticker packs can be copied", "Solo se pueden copiar paquetes de stickers"),
    ("This pack is already on the account", "Este paquete ya está en la cuenta"),
    ("Only packs copied from here can be deleted", "Solo se pueden borrar los paquetes copiados desde aquí"),
    (
        "the account's own sticker packs hold copies that cannot be told apart; this one may be among them",
        "los paquetes de stickers de la cuenta tienen copias que no se pueden distinguir; este puede estar entre ellas",
    ),
    ("the system's random source", "la fuente de azar del sistema"),
    ("No microphone was found", "No se encontró ningún micrófono"),
    ("This person cannot be called", "No se puede llamar a esta persona"),
    ("The call could not be placed", "No se pudo hacer la llamada"),
    ("The call could not be answered", "No se pudo contestar la llamada"),
    ("another call is in progress", "hay otra llamada en curso"),
    ("group calls are not supported yet", "las llamadas de grupo todavía no se pueden hacer"),
    ("you cannot call yourself", "no puedes llamarte a ti mismo"),
    ("not a WhatsApp chat", "no es un chat de WhatsApp"),
    ("no such call", "esa llamada no existe"),
    ("the call is over", "la llamada ya terminó"),
    ("the call is not connected yet", "la llamada todavía no está conectada"),
    ("the call was already answered", "la llamada ya se contestó"),
    ("A voice message has to be Ogg/Opus", "Un mensaje de voz tiene que ser Ogg/Opus"),
    ("Only your own messages can be deleted for everyone", "Solo se pueden borrar para todos tus propios mensajes"),
    (
        "Messages can only be deleted for everyone during 2 days and 12 hours",
        "Los mensajes solo se pueden borrar para todos durante 2 días y 12 horas",
    ),
    ("This number is not on WhatsApp", "Este número no está en WhatsApp"),
    (
        "It could not be confirmed. Look at your chats before trying again",
        "No se pudo confirmar. Mira tus chats antes de volver a intentarlo",
    ),
    (
        "This message is too old to do that here; use the phone",
        "Este mensaje es demasiado antiguo para hacerlo aquí; usa el teléfono",
    ),
    (
        "WhatsApp is still loading the account; try again in a moment",
        "WhatsApp todavía está cargando la cuenta; prueba en un momento",
    ),
    ("This proxy address is not valid", "Esta dirección de proxy no es válida"),
    ("The proxy does not answer", "El proxy no responde"),
    ("The proxy refused the connection", "El proxy rechazó la conexión"),
    (
        "Your account on linked devices is restricted. You can't start new chats right now.",
        "Tu cuenta está restringida en los dispositivos vinculados. Ahora no puedes iniciar chats nuevos.",
    ),
    ("Here a chat can only be emptied for yourself", "Aquí un chat solo se puede vaciar para ti"),
    ("Couldn't exit group.", "No se pudo salir del grupo."),
    ("There is no received message to report yet", "Todavía no hay ningún mensaje recibido que reportar"),
    (
        "Couldn't get older messages. Open WhatsApp on your phone and click here to try again.",
        "No se pudieron obtener los mensajes anteriores. Abre WhatsApp en tu teléfono y pulsa aquí para reintentar.",
    ),
    ("The name cannot be empty", "El nombre no puede quedar vacío"),
    ("Only a person whose number is known can be saved", "Solo se puede guardar a una persona cuyo número se conoce"),
    ("This person asks for a key as well", "Esta persona pide además una clave"),
    ("This person could not be added", "No se pudo añadir a esta persona"),
    (
        "An admin removed this person before; send an invitation instead",
        "Un administrador sacó antes a esta persona; envíale una invitación",
    ),
    ("This person does not let you add them to groups", "Esta persona no permite que la añadas a grupos"),
    ("This person is no longer in the group, or the group has ended", "Esta persona ya no está en el grupo, o el grupo terminó"),
    (
        "This person left the group recently; send an invitation instead",
        "Esta persona salió del grupo hace poco; envíale una invitación",
    ),
    (
        "This person cannot be added to the community; send the link instead",
        "No se puede añadir a esta persona a la comunidad; envíale el enlace",
    ),
    ("The group is full", "El grupo está lleno"),
    ("An admin has to approve this person first", "Antes un administrador tiene que aprobar a esta persona"),
    (
        "This person was already asked for; an admin has to approve it",
        "Ya se pidió añadir a esta persona; falta que un administrador lo apruebe",
    ),
    ("Try again later.", "Inténtalo más tarde."),
    ("Some messages of this person could not be deleted", "No se pudieron borrar algunos mensajes de esta persona"),
    ("The creator of a group cannot be changed", "No se puede cambiar al creador de un grupo"),
    ("A group has only one invitation link", "Un grupo solo tiene un enlace de invitación"),
    ("This invitation is not valid or has expired", "Esta invitación no es válida o caducó"),
    ("Loading…", "Cargando…"),
    ("Rename pack…", "Renombrar paquete…"),
    ("Rename in Confluence", "Renombrar en Confluence"),
    ("Pack name", "Nombre del paquete"),
    ("Restore original name", "Restaurar nombre original"),
    ("Use a single line of 1 to 80 characters for the pack name", "Escribe un nombre de 1 a 80 caracteres en una sola línea"),
    ("Sync to…", "Sincronizar…"),
    ("Sync selected stickers to a network", "Sincronizar los stickers seleccionados con una red"),
    ("Share on WhatsApp · ARTON", "Compartir en WhatsApp · ARTON"),
    ("These stickers are already on this network", "Estos stickers ya están en esta red"),
    ("No linked network is available for this action", "No hay una red vinculada disponible para esta acción"),
    ("Choose one connection. Switching keeps your linked accounts.", "Elige una conexión. Al cambiar, conservas tus cuentas vinculadas."),
    ("Update the Confluence service to choose a connection.", "Actualiza el servicio de Confluence para elegir una conexión."),
    ("Matrix / Beeper", "Matrix / Beeper"),
    ("Use WhatsApp rooms on your Matrix server.", "Usa las salas de WhatsApp de tu servidor Matrix."),
    ("Bridge · WhatsApp Web", "Bridge · WhatsApp Web"),
    ("Link Confluence as a companion device.", "Vincula Confluence como dispositivo adicional."),
    ("Official WhatsApp · ARTON", "WhatsApp oficial · ARTON"),
    ("Use the Android app inside Confluence.", "Usa la app de Android dentro de Confluence."),
    ("Selected", "Seleccionado"),
    ("Link Matrix", "Vincular Matrix"),
    ("Link Beeper", "Vincular Beeper"),
    ("Link a device", "Vincular un dispositivo"),
    ("Open WhatsApp", "Abrir WhatsApp"),
    ("Request access in ARTON", "Solicitar acceso en ARTON"),
    ("Hide the WhatsApp icon", "Ocultar el icono de WhatsApp"),
    ("You can restore it or revoke access in ARTON → Delegated interfaces.", "Puedes restaurarlo o retirar el permiso en ARTON → Interfaces delegadas."),
    ("Check the permission in ARTON and try again.", "Revisa el permiso en ARTON e inténtalo de nuevo."),
    ("Manage local Matrix bridge", "Controlar el puente local de Matrix"),
    ("Start mautrix-whatsapp.service only for Matrix. Remote bridges keep running.", "Inicia mautrix-whatsapp.service solo con Matrix. Los puentes remotos siguen activos."),
    ("Pause WhatsApp", "Pausar WhatsApp"),
    ("Choose a WhatsApp connection", "Elige una conexión de WhatsApp"),
    ("Open WhatsApp in ARTON", "Abrir WhatsApp en ARTON"),
    ("Link with WhatsApp in ARTON", "Vincular con WhatsApp en ARTON"),
    ("Use a temporary view and a phone number code on this device.", "Usa una vista temporal y un código de vinculación con tu número en este equipo."),
    ("WhatsApp · ARTON", "WhatsApp · ARTON"),
    ("Waiting for WhatsApp in ARTON…", "Esperando a WhatsApp en ARTON…"),
    ("Enter my code", "Escribir mi código"),
    ("Choose Link with phone number in WhatsApp. Tap the code field first.", "En WhatsApp, elige Vincular con el número de teléfono y toca el campo del código."),
    ("Text for the selected field", "Texto para el campo activo"),
    ("Insert text", "Insertar texto"),
    ("Backspace", "Borrar carácter"),
    ("Enter", "Intro"),
    ("Pack added to WhatsApp.", "Paquete añadido a WhatsApp."),
    ("WhatsApp did not add the pack. Check your session and try again.", "WhatsApp no añadió el paquete. Revisa tu sesión y vuelve a intentarlo."),
    ("The sticker view ended. Check the pack in WhatsApp. If it did not open, check your session and update ARTON.", "Se cerró la vista de stickers. Revisa el paquete en WhatsApp. Si no se abrió, comprueba tu sesión y actualiza ARTON."),
    ("WhatsApp closed or access ended. Check Interfaces in ARTON and try again.", "Se cerró WhatsApp o terminó el acceso. Revisa Interfaces delegadas en ARTON e inténtalo de nuevo."),
    ("Choose the matching WhatsApp connection in Settings", "Elige la conexión de WhatsApp correspondiente en Ajustes"),
    ("Wait for the WhatsApp call or transfer to finish", "Espera a que termine la llamada o la transferencia de WhatsApp"),
    ("Could not switch the local mautrix-whatsapp.service", "No se pudo cambiar el estado del puente local mautrix-whatsapp.service"),
    ("Could not start ARTON", "No se pudo iniciar ARTON. Revisa que esté instalado."),
    ("No delegation support in ARTON", "Actualiza ARTON para usar las interfaces delegadas."),
    ("ARTON did not approve this operation", "ARTON no autorizó la operación."),
    ("Access to WhatsApp was not granted", "No se concedió acceso a WhatsApp."),
    ("Could not restore the WhatsApp launcher", "No se pudo restaurar el icono de WhatsApp."),
    ("Add pack to WhatsApp…", "Añadir paquete a WhatsApp…"),
    ("Add {} stickers to WhatsApp", "Añadir {} stickers a WhatsApp"),
    ("Pack name (1–128 characters)", "Nombre del paquete (1–128 caracteres)"),
    ("Select 3 to 30 different stickers for one WhatsApp pack.", "Selecciona entre 3 y 30 stickers distintos para un paquete de WhatsApp."),
    (
        "Some stickers are unavailable. Wait for the WebP files to download or select other stickers.",
        "Faltan algunos stickers. Espera a que se descarguen los archivos WebP o elige otros stickers.",
    ),
    (
        "Select only static stickers or only animated stickers for each WhatsApp pack.",
        "Selecciona solo stickers estáticos o solo animados para cada paquete de WhatsApp.",
    ),
    ("Only one works in Confluence at a time. The others stop here and are hidden, but stay linked.", "Solo una funciona en Confluence a la vez. Las demás se detienen aquí y se ocultan, pero siguen vinculadas."),
    ("WhatsApp Web", "WhatsApp Web"),
    ("Confluence as a linked device of the WhatsApp on your phone.", "Confluence como dispositivo vinculado del WhatsApp de tu teléfono."),
    ("Matrix bridge", "Puente de Matrix"),
    ("The WhatsApp rooms of your Matrix server or of Beeper.", "Las salas de WhatsApp de tu servidor Matrix o de Beeper."),
    ("Native WhatsApp", "WhatsApp nativo"),
    ("The Android app itself, inside Confluence through ARTON.", "La app de Android tal cual, dentro de Confluence mediante ARTON."),
    ("With the WhatsApp on this device", "Con el WhatsApp de este equipo"),
    ("Take the session from WhatsApp in ARTON", "Tomar la sesión del WhatsApp de ARTON"),
    ("Opens the app in a view of its own and types the code there.", "Abre la app en una vista propia y escribe ahí el código."),
    ("Sync with WhatsApp in Andromeda", "Sincronizar con el WhatsApp de Andromeda"),
    ("Only to link: types the code into the app in Andromeda or Waydroid.", "Solo para vincular: escribe el código en la app de Andromeda o Waydroid."),
    ("With another phone", "Con otro teléfono"),
    ("Open WhatsApp in ARTON and register your number", "Abre WhatsApp en ARTON y registra tu número"),
    ("WhatsApp is open in ARTON. Close it there to use it here", "WhatsApp está abierto en ARTON. Ciérralo ahí para usarlo aquí"),
    ("ARTON does not give access to the chats of WhatsApp", "ARTON no da acceso a los chats de WhatsApp"),
    ("WhatsApp did not confirm it. Look at the chat before you send it again", "WhatsApp no lo confirmó. Revisa el chat antes de volver a enviarlo"),
    ("WhatsApp did not accept the message in this chat", "WhatsApp no aceptó el mensaje en este chat"),
    ("WhatsApp has not downloaded this file. Open the chat in WhatsApp", "WhatsApp no ha descargado este archivo. Abre el chat en WhatsApp"),
    ("Only text can be sent from here. Share the rest in WhatsApp", "Desde aquí solo se puede enviar texto. Comparte lo demás en WhatsApp"),
    ("WhatsApp is not running", "WhatsApp no está en marcha"),
    ("Access to the chats of WhatsApp was not granted", "No se dio acceso a los chats de WhatsApp"),
    ("Update ARTON to show the chats of WhatsApp here", "Actualiza ARTON para ver aquí los chats de WhatsApp"),
    ("Update ARTON to keep packs in WhatsApp", "Actualiza ARTON para llevar paquetes a WhatsApp"),
    ("WhatsApp needs at least three stickers of a kind", "WhatsApp necesita al menos tres stickers del mismo tipo"),
    ("Delete it in WhatsApp too, under its stickers", "Bórralo también en WhatsApp, en sus stickers"),
    ("No pack waits for WhatsApp", "Ningún paquete espera a WhatsApp"),
    ("Open WhatsApp to see this message", "Abre WhatsApp para ver este mensaje"),
    ("View once message", "Mensaje para ver una vez"),
    ("Add in WhatsApp…", "Añadir en WhatsApp…"),
    ("Do not add it", "No añadirlo"),
    ("{} pack waits for your approval in WhatsApp", "{} paquete espera tu aprobación en WhatsApp"),
    ("{} packs wait for your approval in WhatsApp", "{} paquetes esperan tu aprobación en WhatsApp"),
    ("{} on {}: waits for your approval", "{} en {}: espera tu aprobación"),
    ("How to use it", "Cómo usarlo"),
    ("Chats in Confluence", "Chats en Confluence"),
    ("Original interface", "Interfaz original"),
    ("Its conversations are here with the others. You write text here; the rest is done in WhatsApp.", "Sus conversaciones aparecen aquí con las demás. Aquí escribes texto; lo demás se hace en WhatsApp."),
    ("Its conversations stay in WhatsApp. Your sticker packs can be added to it.", "Sus conversaciones se quedan en WhatsApp. Puedes añadirle tus paquetes de stickers."),
];

/// Whether the interface is in Spanish.
pub fn spanish() -> bool {
    static SPANISH: OnceLock<bool> = OnceLock::new();
    *SPANISH.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .find(|v| !v.is_empty())
            .is_some_and(|v| v.starts_with("es"))
    })
}

/// Translates an interface string; unknown strings come back unchanged.
pub fn tr(s: &'static str) -> &'static str {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    if !spanish() {
        return s;
    }
    TABLE.get_or_init(|| ES.iter().copied().collect()).get(s).copied().unwrap_or(s)
}

/// Translates text that comes from the daemon, when it is a known string.
pub fn tr_dyn(s: &str) -> String {
    if !spanish() {
        return s.to_string();
    }
    spanish_of(s)
}

/// What stands for the `{}` of `pattern` in `text`, when the rest of the
/// two is the same and that part is on one line.
fn fit<'a>(pattern: &str, text: &'a str) -> Option<&'a str> {
    let (before, after) = pattern.split_once("{}")?;
    let inner = text.strip_prefix(before)?.strip_suffix(after)?;
    (!inner.is_empty() && !inner.contains('\n')).then_some(inner)
}

/// Lengths of time as the daemon and the networks write them. Each one is an
/// entry of the table.
const SPANS: [&str; 6] = ["1 second", "{} seconds", "1 minute", "{} minutes", "1 hour", "{} hours"];

fn whole(text: &str) -> Option<&'static str> {
    ES.iter().find(|(en, _)| *en == text).map(|(_, es)| *es)
}

/// The Spanish for a length of time, as in "5 minutes".
fn span(text: &str) -> Option<String> {
    SPANS.iter().find_map(|en| {
        if *en == text {
            return whole(en).map(str::to_string);
        }
        let number = fit(en, text).filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?;
        Some(whole(en)?.replacen("{}", number, 1))
    })
}

/// The Spanish for a sentence that asks to wait: the time in it is
/// translated too. Only there: a poll may well be called "5 minutes".
fn waiting(text: &str) -> Option<String> {
    ES.iter().filter(|(en, _)| en.contains("wait {}")).find_map(|(en, es)| Some(es.replacen("{}", &span(fit(en, text)?)?, 1)))
}

/// Whether an entry is no more than a number and what it counts, as in
/// "{} files". Such an entry fits nothing but a number: any sentence that
/// ends in that word would do otherwise.
fn counts(entry: &str) -> bool {
    entry.strip_prefix("{} ").is_some_and(|what| !what.contains(' '))
}

/// The Spanish for a text the table holds: as it is, or with a name or a
/// number where the entry has its `{}`, as in "Poll: Lunch?".
fn direct(text: &str) -> Option<String> {
    let known = whole(text).map(str::to_string).or_else(|| waiting(text));
    known.or_else(|| {
        ES.iter().find_map(|(en, es)| {
            let inner = fit(en, text)?;
            (!counts(en) || inner.bytes().all(|b| b.is_ascii_digit())).then(|| es.replacen("{}", inner, 1))
        })
    })
}

/// The Spanish for a text of the daemon or of a network, as far as the
/// table knows it. What the user or the other side wrote inside such a
/// text (a name, a title, a caption) is never translated.
fn spanish_of(s: &str) -> String {
    if let Some(known) = direct(s) {
        return known;
    }
    // What a message is, and under it the text that came with it.
    if let Some((head, text)) = s.split_once('\n') {
        let said = spanish_of(head);
        return if said == head { s.to_string() } else { format!("{said}\n{text}") };
    }
    // A prompt may carry a hint of the user's own after it.
    if let Some((head, hint)) = s.split_once(" (hint: ") {
        let said = spanish_of(head);
        return if said == head { s.to_string() } else { format!("{said} (pista: {hint}") };
    }
    // An error and its cause, as in "could not sign in: the server does
    // not answer". The longest known beginning is the error.
    let chain = s.rmatch_indices(": ").find_map(|(at, _)| Some((direct(&s[..at])?, &s[at + 2..])));
    if let Some((error, cause)) = chain {
        return format!("{error}: {}", spanish_of(cause));
    }
    // Several sentences in a row, as in "That code is not right. Enter
    // the code…".
    let parts: Vec<&str> = s.split_inclusive(". ").collect();
    if parts.len() > 1 {
        let said: Vec<String> = parts.iter().map(|part| spanish_of(part.trim_end())).collect();
        if said.iter().zip(&parts).any(|(said, part)| said != part.trim_end()) {
            return said.join(" ");
        }
    }
    s.to_string()
}

/// What is known of an error of the daemon or of a network, in English and in
/// Spanish: all of it, its beginning, or a cause it ends with. Of what nobody
/// knows nothing is given.
fn known_of(s: &str) -> Option<(String, String)> {
    if let Some(es) = direct(s) {
        return Some((s.to_string(), es));
    }
    let beginning = s.rmatch_indices(": ").find_map(|(at, _)| Some((&s[..at], direct(&s[..at])?, &s[at + 2..])));
    match beginning {
        Some((en, es, cause)) => Some(match known_of(cause) {
            Some((more, mas)) => (format!("{en}: {more}"), format!("{es}: {mas}")),
            None => (en.to_string(), es),
        }),
        None => known_of(s.split_once(": ")?.1),
    }
}

/// The part of an error that the user can be told, in their language.
pub fn known(error: &str) -> Option<String> {
    known_of(error).map(|(en, es)| if spanish() { es } else { en })
}

/// Translates a string with one `{}` placeholder and fills it in.
pub fn trf(s: &'static str, arg: &str) -> String {
    tr(s).replacen("{}", arg, 1)
}

/// Fills the first `{}` of `template` with `a` and the second one with `b`.
/// The template is cut at its placeholders, so that a value that holds a
/// `{}` itself stays as it is.
fn fill2(template: &str, a: &str, b: &str) -> String {
    let mut parts = template.splitn(3, "{}");
    let mut out = parts.next().unwrap_or_default().to_string();
    for (value, rest) in [a, b].iter().zip(parts) {
        out.push_str(value);
        out.push_str(rest);
    }
    out
}

/// Translates a string with two `{}` placeholders and fills them in, in the
/// order they come in the translation.
pub fn trf2(s: &'static str, a: &str, b: &str) -> String {
    fill2(tr(s), a, b)
}

/// What stands between the units and the decimals of a number.
pub fn decimal_mark() -> char {
    if spanish() { ',' } else { '.' }
}

/// Translates a string that counts something and fills the count in:
/// `one` is the wording for exactly one, `many` for any other number.
pub fn trn(one: &'static str, many: &'static str, count: usize) -> String {
    trf(if count == 1 { one } else { many }, &count.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_texts_of_the_daemon_are_translated() {
        assert_eq!(spanish_of("Looking for the server…"), "Buscando el servidor…");
        assert_eq!(spanish_of("Waiting for this message"), "A la espera de este mensaje");
        assert_eq!(spanish_of("the server rejected the user name or password"), "el servidor rechazó el usuario o la contraseña");
        // What is not in the table stays as it came.
        assert_eq!(spanish_of("M_UNKNOWN: something odd. Try later"), "M_UNKNOWN: something odd. Try later");
        assert_eq!(spanish_of(""), "");
    }

    #[test]
    fn what_someone_wrote_inside_a_text_is_left_alone() {
        // The title of a poll, even when it is a known text itself.
        assert_eq!(spanish_of("Poll: Lunch?"), "Encuesta: Lunch?");
        assert_eq!(spanish_of("Poll: Location"), "Encuesta: Location");
        assert_eq!(spanish_of("Poll: untitled"), "Encuesta: sin título");
        assert_eq!(spanish_of("Enter the code sent to a***@b.c"), "Escribe el código enviado a a***@b.c");
        // The text that came with a message, under what the message is.
        assert_eq!(spanish_of("Paid media\nSticker\nPoll"), "Contenido de pago\nSticker\nPoll");
        assert_eq!(spanish_of("Sold out\nPaid media"), "Sold out\nPaid media");
        // A hint the user set for the password.
        assert_eq!(
            spanish_of("That password is not right. Enter your two-step verification password (hint: Poll: Call)"),
            "Esa contraseña no es correcta. Escribe tu contraseña de verificación en dos pasos (pista: Poll: Call)"
        );
    }

    #[test]
    fn an_error_is_translated_with_its_cause() {
        assert_eq!(
            spanish_of("could not sign in: the server does not answer: error sending request"),
            "no se pudo iniciar sesión: el servidor no responde: error sending request"
        );
        // This one always comes with the cause after it.
        assert_eq!(
            spanish_of("Telegram does not answer; check the network and try again: deadline has elapsed"),
            "Telegram no responde; revisa la red y vuelve a intentarlo: se agotó el tiempo de espera"
        );
        assert_eq!(
            spanish_of("WhatsApp did not link this device: update WhatsApp on the phone and try again"),
            "WhatsApp no vinculó este dispositivo: actualiza WhatsApp en el teléfono y vuelve a intentarlo"
        );
        // A text that has a colon of its own, and a cause behind it.
        assert_eq!(
            spanish_of("this person cannot be written to: one of you blocked the other: rpc error 400"),
            "no se puede escribir a esta persona: uno de los dos bloqueó al otro: rpc error 400"
        );
        assert_eq!(
            spanish_of("Telegram asks to wait 67 minutes before trying again: rpc error 420: FLOOD_WAIT"),
            "Telegram pide esperar 67 minutos antes de volver a intentarlo: rpc error 420: FLOOD_WAIT"
        );
        assert_eq!(
            spanish_of("Telegram asks to wait 1 seconds before trying again"),
            "Telegram pide esperar 1 segundo antes de volver a intentarlo"
        );
        assert_eq!(spanish_of("account telegram-2 is not connected"), "la cuenta telegram-2 no está conectada");
    }

    #[test]
    fn of_an_error_only_what_is_known_is_told() {
        let known = |error| known_of(error).map(|(_, es)| es);
        assert_eq!(known("could not sign in: M_FORBIDDEN: rpc"), Some("no se pudo iniciar sesión".to_string()));
        assert_eq!(
            known("sending: could not sign in: the server does not answer: os error 5"),
            Some("no se pudo iniciar sesión: el servidor no responde".to_string())
        );
        assert_eq!(known("M_UNKNOWN: something odd"), None);
        assert_eq!(known(""), None);
    }

    #[test]
    fn sentences_in_a_row_are_translated_one_by_one() {
        assert_eq!(
            spanish_of("That code is not right. Enter the code you got by SMS"),
            "Ese código no es correcto. Escribe el código que te llegó por SMS"
        );
        assert_eq!(
            spanish_of("That code has expired and another one is on its way. Enter the last 4 digits of the number that has just called you"),
            "Ese código caducó y ya va otro en camino. Escribe los últimos 4 dígitos del número que te acaba de llamar"
        );
    }

    #[test]
    fn the_time_in_a_wait_is_translated_too() {
        assert_eq!(spanish_of("The network asks to wait 30 seconds"), "La red pide esperar 30 segundos");
        assert_eq!(spanish_of("The network asks to wait 1 hour"), "La red pide esperar 1 hora");
        assert_eq!(
            spanish_of("Telegram asks to wait 1 minute before trying again: rpc error 420"),
            "Telegram pide esperar 1 minuto antes de volver a intentarlo: rpc error 420"
        );
        // What someone named after a time keeps its name.
        assert_eq!(spanish_of("Poll: 5 minutes"), "Encuesta: 5 minutes");
        // And a time nobody knows how to say stays as it came.
        assert_eq!(spanish_of("The network asks to wait a while"), "La red pide esperar a while");
    }

    #[test]
    fn a_count_fits_nothing_but_a_number() {
        assert_eq!(spanish_of("12 files"), "12 archivos");
        assert_eq!(spanish_of("the store has lost its files"), "the store has lost its files");
        assert_eq!(spanish_of("no answer in 20 seconds"), "no answer in 20 seconds");
    }

    #[test]
    fn trf2_fills_both_placeholders_in_order() {
        assert_eq!(fill2("{} of {}", "45 %", "1.2 MB"), "45 % of 1.2 MB");
        // A value with a placeholder of its own is a value like any other.
        assert_eq!(fill2("{} of {}", "{}", "b"), "{} of b");
        assert_eq!(fill2("<{}|{}>", "a", "{}"), "<a|{}>");
        assert_eq!(fill2("nothing", "a", "b"), "nothing");
    }

    // The table above is also read by a tool, as pairs of texts: the
    // tests keep clear of writing two texts side by side as it does.
    const ONE: &str = "{} sticker could not be changed";
    const MANY: &str = "{} stickers could not be changed";

    #[test]
    fn the_part_that_fills_an_entry_is_found() {
        let poll = "Poll: {}";
        assert_eq!(fit(poll, "Poll: Lunch?"), Some("Lunch?"));
        assert_eq!(fit(poll, "Poll: "), None);
        assert_eq!(fit(poll, "Poll: one\ntwo"), None);
        assert_eq!(fit(poll, "Game: Chess"), None);
        let account = "account {} is not connected";
        assert_eq!(fit(account, "account wa-1 is not connected"), Some("wa-1"));
        let plain = "Poll";
        assert_eq!(fit(plain, "Poll"), None);
    }

    #[test]
    fn counts_take_the_wording_of_their_number() {
        // Without a Spanish locale the source strings come back filled in.
        if spanish() {
            return;
        }
        assert_eq!(trn(ONE, MANY, 1), "1 sticker could not be changed");
        assert_eq!(trn(ONE, MANY, 2), "2 stickers could not be changed");
        assert_eq!(trn(ONE, MANY, 0), "0 stickers could not be changed");
    }

    #[test]
    fn the_table_is_sound() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for (en, es) in ES {
            assert!(!en.is_empty() && !es.is_empty(), "empty entry at {en:?}");
            // The same places to fill in on both sides.
            assert_eq!(en.matches("{}").count(), es.matches("{}").count(), "{en:?}");
            // An entry listed twice says the same both times.
            if let Some(first) = seen.insert(*en, *es) {
                assert_eq!(first, *es, "{en:?} has two translations");
            }
        }
        // Both wordings of every count are there.
        let counted = [
            ONE,
            MANY,
            "{} sticker will be deleted from the library and from the networks where it can be removed.",
            "{} stickers will be deleted from the library and from the networks where they can be removed.",
            "The copy made by the sync will be removed from the networks. The stickers stay in the library.",
            "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.",
            "1 file",
            "{} files",
            "1 account",
            "{} accounts",
            "1 needs attention",
            "{} need attention",
            "1 member",
            "{} members",
        ];
        for key in counted {
            assert!(seen.contains_key(key), "{key:?}");
        }
        for key in SPANS {
            assert!(seen.contains_key(key), "{key:?}");
        }
    }
}
