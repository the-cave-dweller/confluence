# Telegram: las credenciales de la aplicación

Telegram pide a cada programa que se conecta un par propio: un `api_id` (un número) y un `api_hash` (32 letras y
números). No son tu cuenta ni tu contraseña: identifican al **programa**. Los clientes oficiales los traen dentro;
por eso ahí solo escaneas un código. Aquí pasa lo mismo en cuanto el programa tenga los suyos.

Se consiguen una sola vez y tardan unos dos minutos.

## 1. Conseguir el par

1. Abre <https://my.telegram.org> en un navegador y escribe tu número con el prefijo del país (`+52…`).
2. Telegram te manda un código **por un mensaje de Telegram** (no por SMS). Escríbelo en la página.
3. Entra en **API development tools**.
4. Rellena el formulario:
   - *App title*: el nombre del programa.
   - *Short name*: una palabra, de 5 a 32 letras o números.
   - *Platform*: **Desktop**.
   - *URL* y *Description* pueden quedar vacíos.
5. Pulsa **Create application**. La página muestra **App api_id** y **App api_hash**.

Ese par es una credencial: no lo pegues en chats ni lo subas a un repositorio público. Telegram solo deja crear
una aplicación por cuenta, y la página lo sigue mostrando cada vez que vuelvas a entrar.

## 2. Usarlo

Los paquetes públicos se distribuyen sin credenciales integradas. Usa la opción b
para introducirlas en la aplicación. Reserva la opción a para compilaciones privadas.

Hay dos formas; elige una.

### a) Dentro del programa (los usuarios solo escanean el QR)

Copia `telegram-api.env.example` a `telegram-api.env`, en la raíz del código, y rellena las dos líneas:

```
CONFLUENCE_TELEGRAM_API_ID=1234567
CONFLUENCE_TELEGRAM_API_HASH=0123456789abcdef0123456789abcdef
```

Vuelve a compilar. A partir de ahí *Añadir cuenta → Telegram* ya no pregunta por credenciales: solo
**Entrar con un código QR** o el número de teléfono. `telegram-api.env` está en `.gitignore`. Para compilar en
GitHub Actions, guarda los dos valores como secretos del repositorio (`TELEGRAM_API_ID` y `TELEGRAM_API_HASH`).

### b) Escribirlo una vez en la app

Sin recompilar: en *Añadir cuenta → Telegram* aparecen los campos **API ID** y **API hash**. Se escriben una vez;
el servicio guarda el par en `~/.config/confluence/telegram.json` (solo legible por ti) y no vuelve a pedirlo.

## 3. Entrar

- **Con QR**: en el Telegram del teléfono, *Ajustes → Dispositivos → Vincular dispositivo de escritorio*, y
  escanea el código que muestra la app.
- **Con el número**: Telegram manda un código a tus otros dispositivos. Si tienes verificación en dos pasos,
  pide además tu contraseña.
