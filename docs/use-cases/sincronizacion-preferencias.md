# Casos de uso: portabilidad y sincronización

- **Estado:** UC-17/18 están implementados localmente; login Tauri, Google OIDC/PKCE detrás de flag, revocación de sesiones y cliente manual/automático también. Pendientes pruebas reales de reconexión, credenciales Google y validación VPS; historial cloud paginado/restaurable/borrable implementado localmente. TOTP, challenge, códigos y cola transaccional de avisos están integrados localmente; UC-21 implementa recuperación administrativa local tras perder todos los factores; queda ensayo en VPS/Resend. UC-22 tiene sitio/contrato local estático, pero no comprobaciones de salud por componente ni operación VPS. UC-25 implementa restablecimiento de contraseña con PIN, aún sin despliegue VPS/Resend.
- **Especificación:** [plan de sincronización](../plans/sincronizacion-preferencias.md).
- **Diseño técnico:** [diseño formal](../designs/sincronizacion-preferencias-y-portabilidad.md).

## UC-17 — Exportar/importar perfil sin cuenta

**Actor:** usuario de Laural.

**Precondición:** Laural tiene configuración local; no se requiere red ni cuenta.

**Flujo:** la persona exporta preferencias/perfiles sin claves, importa el archivo en otro equipo, revisa la vista previa y elige fusionar o reemplazar.

**Aceptación:** el formato versionado se valida antes de escribir; las copias se crean antes de reemplazar; errores/corrupción no dejan una importación parcial; las claves siguen en Credential Manager.

## UC-18 — Transferir claves con un archivo protegido

**Actor:** usuario de Laural.

**Precondición:** existe una clave guardada para un perfil.

**Flujo:** la persona activa **Incluir claves**, establece contraseña, exporta y luego introduce la contraseña al importar el archivo.

**Aceptación:** sin contraseña no hay claves en el archivo; cifrado autenticado con parámetros acotados; claves descifradas solo en memoria y escritas directamente a Credential Manager; el reemplazo de varias credenciales se revierte si falla.

## UC-19 — Iniciar sesión y preparar la cuenta

**Actor:** usuario con una cuenta.

**Precondición:** cuenta verificada, servicio publicado/habilitado y preferencias locales.

**Flujo:** desde Configuración → Cuenta y sincronización, Laural abre el navegador externo. Tras autenticarse, el navegador redirige al listener local de un solo uso; Rust valida `state`, canjea el código con PKCE y guarda el token en Credential Manager. El panel no recibe el token.

**Aceptación:** redirect limitado a loopback, código de un solo uso, `state` validado, canje HTTPS y PKCE; token ausente del WebView y guardado en Credential Manager. Al quitar la cuenta, Laural intenta revocar la sesión actual y borra siempre el token local; si no obtiene confirmación, avisa que la sesión remota podría seguir válida hasta caducar. Ningún secreto de proveedor se envía.

## UC-20 — Sincronizar, desconectarse y resolver conflicto

**Actor:** usuario con sync habilitado en uno o más dispositivos.

**Flujo implementado inicialmente:** la persona pulsa **Sincronizar ahora** para la primera carga/comparación. Tras fijar una línea base, los cambios guardados intentan subir en segundo plano; Laural revisa al abrir/iniciar sesión y cada tres horas. El cliente persiste la línea base/revisión y un indicador pendiente. Sin conexión conserva cambios locales y reintenta; si la revisión remota avanzó, detiene la escritura y presenta la elección sin diff. Al aplicar nube Rust vuelve a validar la revisión y crea antes una copia `.laural` sin claves.

**Pendiente:** ensayar desconexión/reconexión, suspensión/reanudación, conflicto concurrente y despliegue real del VPS en Windows.

**Aceptación:** escritura condicional e idempotente; no hay «última escritura gana» silenciosa; no se muestran diferencias por campo; la implementación conserva versiones cloud consultables/restaurables y crea copia local antes de aplicar; un schema futuro/corrupto no se trata como nube vacía.

## UC-21 — Recuperar cuenta tras perder factores

**Actor:** titular de cuenta y administrador del servicio.

**Flujo:** al activar MFA, Laural ofrece códigos de recuperación de un solo uso. Si se pierden todos los factores, el titular verifica el buzón con PIN de seis dígitos válido cinco minutos y solicita revisión. El administrador evalúa evidencia preexistente independiente; solo si aprueba, se envía un enlace de un solo uso por 30 minutos para registrar un TOTP nuevo. El titular confirma el TOTP y después vuelve a iniciar sesión con su contraseña y el factor nuevo.

**Aceptación:** el PIN solo verifica el buzón y nunca inicia sesión ni retira MFA. La aprobación requiere prueba independiente preexistente y no cambia la cuenta por sí misma. El TOTP nuevo debe confirmarse antes de sustituir factores; entonces se eliminan passkeys y códigos previos, se revocan sesiones y logins pendientes, se encola aviso de seguridad y se muestran códigos nuevos una sola vez. El enlace no crea sesión ni concede acceso a preferencias. Sin prueba suficiente se deniega la solicitud.

## UC-22 — Consultar estado público

**Actor:** visitante sin cuenta.

**Flujo:** abre `https://apps.laurafernandezenfermeria.com/laural/status` para consultar salud general, incidentes, acciones en curso y ventanas de mantenimiento.

**Aceptación objetivo:** no requiere autenticación; no muestra usuarios, logs, IPs, claves ni diagnósticos internos; muestra estados comprobados de API/sync/correo e indica desconocido junto con la hora del último chequeo válido. La implementación actual solo valida estado general y avisos estáticos; faltan estados por componente, comprobación viva y despliegue. La página estática sobrevive a una caída de API/DB, pero no a una caída completa del VPS/red.

## UC-25 — Restablecer contraseña mediante PIN

**Actor:** titular de una cuenta verificada.

**Flujo:** solicita el restablecimiento con su correo; Laural responde igual exista o no la cuenta. Si existe, recibe un PIN de seis dígitos válido cinco minutos. Introduce el PIN y una contraseña nueva de 12 a 128 caracteres.

**Aceptación:** el PIN tiene HMAC separado por propósito, cinco intentos, un solo uso y límites por cuenta/IP. PIN incorrecto o cuenta inexistente no inicia sesión. Al cambiar la contraseña se revocan todas las sesiones activas; no se crea sesión ni se retiran/cambian factores MFA. Resend y PostgreSQL reales requieren despliegue/validación antes de habilitar la ruta públicamente.

## UC-26 — Recibir aviso al cambiar un factor de seguridad

**Actor:** titular de una cuenta verificada con TOTP.

**Flujo:** tras confirmar la activación o desactivación de TOTP, o confirmar la rotación de códigos de recuperación, el servicio guarda el evento en PostgreSQL junto al cambio. Un trabajador lo entrega al correo verificado mediante Resend; ante fallos temporales, reintenta con una clave idempotente.

**Aceptación:** no se envía antes de confirmar la operación; el mensaje no contiene códigos de recuperación, IP, ubicación ni datos del dispositivo. Tras ocho fallos el evento queda abandonado y los resultados terminales se eliminan tras 30 días. Entrega y alertas reales en VPS siguen pendientes.

## UC-27 — Eliminar la cuenta de sincronización

**Actor:** titular de una cuenta con sesión local activa.

**Flujo:** desde Cuenta, la persona inicia sesión otra vez para renovar la autenticación si hace falta, escribe `ELIMINAR` y confirma la solicitud. El servidor borra la cuenta y sus datos vinculados en una transacción. La app elimina del Credential Manager la sesión y borra la línea base local de sync.

**Aceptación:** la sesión debe haberse emitido en los últimos diez minutos; con TOTP, login exige completar ese factor. Frase incorrecta no modifica datos; la ruta limita intentos. El borrado en cascada cubre snapshots, idempotencias, sesiones, desafíos y factores sin tocar otra cuenta. La configuración, perfiles y API keys locales permanecen. Si se pierde la respuesta de red, el resultado puede ser indeterminado y la UI debe advertir antes de reintentar.

## UC-28 — Consultar y restaurar historial de preferencias en nube

**Actor:** titular de una cuenta con sincronización habilitada y riesgo de VPS aceptado en el equipo.

**Flujo:** desde Configuración, abre el historial paginado, revisa fechas/revisiones y elige restaurar o eliminar una versión. Al restaurar, Laural confirma la revisión actual del servidor y usa una clave idempotente; el servidor publica el snapshot elegido como revisión nueva y conserva el actual. El cliente genera una copia local `.laural` antes de aplicar la configuración restaurada.

**Aceptación:** el historial no caduca automáticamente, solo lo ve y administra su cuenta, cada versión es inmutable salvo borrado explícito, el borrado de cuenta elimina las versiones en cascada, y ninguna API key aparece en ellas. Un conflicto concurrente no sobrescribe datos. La pérdida total del VPS puede destruir historial y cuenta: no hay copia de desastre fuera del servidor.
