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
