# Modelo de amenazas

## Alcance

Versión inicial de Laural para escritorio Windows: frontend Tauri, procesos PTY, proveedor de modelos, almacenamiento local, proyectos seleccionados y acciones del agente.

## Activos

- API keys y URLs de proveedores.
- Código, archivos de configuración y credenciales que aparecen en salida de terminal.
- Integridad de los archivos del proyecto.
- Sesiones y procesos shell del usuario.
- Contexto enviado a un proveedor local o remoto.
- Metadatos locales de las acciones recientes del agente.

## Actores y amenazas

| Actor / evento | Amenaza | Mitigación actual | Riesgo residual |
| --- | --- | --- | --- |
| Modelo equivocado o prompt injection en proyecto | Proponer acciones que ignoran la solicitud | Contexto se etiqueta como dato no confiable; UI presenta un plan | El modelo puede generar texto dañino o confuso. |
| Comando peligroso propuesto | Borrar, exfiltrar, cambiar permisos, debilitar antivirus, elevar privilegios o instalar software | Confirmación/reglas/automático; clasificación heurística por shell y ejecutable detecta operaciones frecuentes, alias conocidos, scripts, acciones Git, algunos gestores de paquetes, lanzadores de privilegios (`runas`, `gsudo`, `doas`, `su`, `pkexec`) y cambios de preferencias Defender. En automático/por reglas, PowerShell solo permite consultas `Get-Location` y `Get-ChildItem` calificadas con el módulo oficial y sin parámetros de variables de salida | No interpreta perfiles del usuario, funciones o alias personalizados; las demás consultas pueden tener efectos de proveedor o consumir recursos, los comandos aún pueden evadir el filtro y no hay aislamiento de proceso. |
| Ruta manipulada o directorio reemplazado concurrentemente | Escribir o eliminar fuera del proyecto | Rutas relativas, cadena canónica de directorios fijada, rechazo de reparse points, renombrado por handle sin sobrescritura y backup | El proceso podría interrumpirse entre los dos renombrados; el original queda recuperable desde el backup. |
| Proveedor remoto | Retención o uso del contexto enviado | El usuario configura host; HTTPS requerido; contexto acotado | Política del proveedor controla retención y uso. |
| Proveedor devuelve la API key dentro de un error HTTP | Mostrar accidentalmente la credencial en la interfaz o en registros copiados por el usuario | Los mensajes de error de modelos, chat, streaming y planificación redactan la clave configurada y limitan el detalle mostrado; una prueba HTTP local simula un 401 que la refleja | La redacción exacta no detecta transformaciones o codificaciones del secreto hechas por el proveedor; no registrar cuerpos HTTP sin redacción. |
| Proveedor redirige la petición autenticada | Reenviar clave o contexto a un host distinto | El cliente HTTP no sigue redirecciones; regresión local comprueba el rechazo | El host configurado recibe la solicitud original y puede procesar los datos según su política. |
| Contenido web o XSS en WebView | Ejecutar JavaScript con acceso a comandos Tauri | CSP local con `script-src 'self'`, sin scripts remotos ni `unsafe-eval`; el plugin opener solo se invoca desde Rust para la URL HTTPS fija del login y no se habilita a JavaScript | Código local comprometido o una vulnerabilidad del WebView aún puede alcanzar permisos de la ventana. |
| Endpoint o proyecto hostil | Agotar memoria con respuestas HTTP o árboles de archivos grandes | Límites de tamaño de respuesta y presupuesto de entradas al recorrer proyectos | El usuario aún puede consumir recursos al abrir voluntariamente un proyecto grande o iniciar muchas terminales. |
| Muchas pestañas o salida simultánea | Crear procesos shell sin límite o multiplicar trabajo de renderizado por terminal | Máximo de 16 sesiones, eventos PTY dirigidos a la sesión correspondiente y lotes de deltas del chat cada 50 ms | Dieciséis procesos todavía pueden consumir CPU y memoria según el shell, los programas iniciados y su salida. |
| Fuga de API key | Incluir clave en logs, archivos o repo | Windows Credential Manager nativo; clave verificada tras guardar; no se guarda en JSON. Transferencia futura exige archivo cifrado con contraseña y nunca permite exportación de claves en claro. | Malware con acceso a la cuenta o proceso comprometido puede recuperar la clave mientras Laural la usa; el almacén local no es impenetrable. |
| Binario comprometido | Ejecutar código no revisado | El updater verifica la firma criptográfica del paquete; el código y las releases son públicos | Los instaladores no tienen Authenticode; la publicación, la clave y la instalación limpia requieren validación continua. |
| Manifiesto o instalador de actualización sustituido | Ejecutar un instalador malicioso | HTTPS, manifiesto publicado desde el repositorio y validación de firma criptográfica del paquete con clave pública embebida | El compromiso de la cuenta/repo o la pérdida de la clave privada permite publicar actualizaciones; GitHub Actions y la cadena de compilación siguen dentro de la confianza. |
| Acción externa de CI comprometida o tag de publicación no autorizado | Exfiltrar la clave de firma o publicar una versión maliciosa | Acciones externas fijadas a SHA completos; permisos vacíos por defecto; `contents: write` limitado al job de publicación; validación de ancestro de `main`; ruleset GitHub para creación/actualización/borrado de tags `v*` limitado a la cuenta administradora | `main` no tiene protección de PR/revisión; el administrador, su cuenta y la clave de firma siguen siendo autoridad de confianza. |

## Límites de seguridad

- Laural **no** es sandbox de shell ni de modelo.
- Los comandos se ejecutan con la identidad y permisos del usuario de Windows.
- El modo automático puede aceptar comandos que el clasificador no detecte como peligrosos.
- El proveedor recibe prompts y contexto que el usuario envía, según su configuración.
- Permisos Tauri y CSP deben mantenerse revisados; no habilitar plugins/capacidades genéricas sin justificación.
- La firma del updater autentica paquetes frente a una clave de publicación; no aísla el workflow, no evita compromiso de la clave y no equivale a firma Authenticode.

## Tratamiento de alto impacto

La política debe preferir confirmación para eliminación amplia, cambios de sistema, administración, red y despliegue. Las nuevas reglas automáticas necesitan ejemplos adversariales y revisión por pares. Toda acción debe poder asociarse a plan, terminal y resultado. La cancelación inicial puede mandar Ctrl+C al PTY, pero no garantiza detener procesos hijos, procesos que ignoran Ctrl+C ni deshacer efectos ya realizados.

## Mejoras requeridas antes de release estable

1. Validar rutas ante symlinks y sustitución de directorio entre comprobación y escritura.
2. Validar parada/cancelación por shell y diseñar terminación fiable de procesos hijos.
3. Definir qué comandos pueden ejecutarse en automático; incorporar pruebas de política en el proceso del proyecto antes de cambiar esa lógica.
4. Verificar que errores y diagnósticos no imprimen claves ni cuerpos completos de solicitudes.
5. Instalar desde cero y revisar permisos, firma y actualizaciones de la aplicación.

El backend comprueba la URL completa del perfil antes de consultar su clave al probar la conexión o actualizar el perfil. Las reglas de comandos exigen coincidencia exacta. Incluso una consulta de Git depende del ejecutable, la configuración y el entorno del shell del usuario.

La auditoría inicial está registrada en [audit-report.md](audit-report.md). Los límites de respuesta HTTP, recorrido de proyectos, escrituras y concurrencia se aplican en backend. La CSP no convierte la aplicación en sandbox: la sesión de terminal hereda los permisos de Windows del usuario.
# Actualización de seguridad de M3

Los cambios aprobados del agente se preparan en el mismo directorio antes de reemplazar un archivo. Windows conserva la versión anterior en `.laural-backups`. La creación usa una operación exclusiva para no pisar un archivo creado entre la revisión y la aplicación.

En Windows, Laural abre el archivo original sin compartir escritura ni borrado durante el reemplazo. Si un editor mantiene un handle de escritura, la operación falla y el contenido externo queda intacto; los escritores nuevos también quedan impedidos mientras Laural conserva su handle. Los cambios hechos antes de iniciar la operación se guardan como versión previa si el reemplazo puede comenzar. La regresión Windows cubre el editor concurrente. La carpeta `.laural-backups` ocupa espacio hasta que el usuario la limpie manualmente. La restauración desde la interfaz sigue pendiente.
La restauración del agente requiere confirmación explícita y solo acepta versiones regulares bajo el directorio de copias. En Windows mantiene fijados los directorios intermedios y abre la copia con `FILE_FLAG_OPEN_REPARSE_POINT`, sin compartir escritura/borrado, para impedir que se redirija o sustituya mientras se lee. Cada restauración genera una nueva copia del archivo actual. Antes del reemplazo atómico, la escritura vuelve a comprobar que el destino siga siendo un archivo ordinario. La llamada Win32 aún opera por nombre de ruta, por lo que permanece una ventana de carrera entre esa última comprobación y la operación del sistema.
La limpieza de copias requiere confirmación, fija cada directorio intermedio y solo elimina archivos regulares del archivo elegido bajo el almacén de copias. El archivo de trabajo actual se conserva; los enlaces y rutas fuera del almacén se ignoran.
La autorización del agente considera metacaracteres de PowerShell, CMD, Bash y WSL para los modos automático y reglas. La confirmación humana permite expresamente comandos complejos. El shell, sus aliases y perfiles personalizados siguen fuera de una sandbox.

El agente puede preparar comandos aunque no haya proyecto seleccionado; esos comandos se envían a la terminal activa, que conserva su directorio y permisos actuales. Sin proyecto, el backend impide las acciones estructuradas `write_file` para conservar el límite de ruta y los backups. Esto no confina comandos del shell: un comando explícito puede leer o modificar rutas fuera del directorio actual, y el filtro de riesgo es heurístico. La app sigue mostrando el comando y aplicando las reglas/aprobaciones configuradas.

Las órdenes `taskkill` y `Stop-Computer` requieren aprobación manual antes de la ejecución automática o por reglas. La clasificación conserva como consultas de lectura `tasklist` y `Get-Process`; sigue siendo una heurística y no una sandbox.

El subcomando `git config` también requiere aprobación aunque modifique configuración local, global o del sistema, o aparezca tras opciones como `git -C`. Esto reduce la persistencia de aliases que ejecutan comandos y sustituciones de herramientas; por simplicidad, también pide aprobación para consultas `git config`.

Docker puede ejecutar código dentro de contenedores, construir imágenes, modificar recursos o copiar datos hacia/desde el host. `run`, `exec`, Compose y las operaciones mutadoras conocidas requieren aprobación. Las consultas Compose reconocidas se permiten, salvo `config --output`; opciones antes de una consulta requieren revisión conservadora. Esta política no convierte Docker en un sandbox del host.

Los comandos `npx`, `pnpm`, `yarn`, `bun`/`bunx`, `corepack`, `deno`, `pipx` y `uvx` pueden ejecutar scripts, runtimes o paquetes descargados. La política los clasifica como lanzadores de ejecución y exige revisión antes de la autorización por reglas o automática.

`cmdkey` y `vaultcmd` pueden persistir o eliminar credenciales de Windows. Las operaciones de cambio y las desconocidas requieren aprobación; las consultas `/list` y la ayuda explícita se conservan como lectura. La salida de listados sigue pudiendo revelar nombres de destinos al contexto de terminal.

Los clientes SSH/SCP/SFTP, PuTTY, PsExec y WinRS pueden ejecutar acciones o modificar archivos en equipos remotos; `ssh-add` modifica el agente de claves local. Los cmdlets PowerShell para crear, conectar, desconectar o cerrar sesiones remotas cambian el contexto de ejecución. Todos requieren aprobación manual antes de aplicar reglas o automatización.

`msiexec` puede instalar paquetes con acciones personalizadas; `wmic` puede iniciar procesos; `bitsadmin` puede mantener tareas de transferencia; y `certutil` puede descargar, transformar archivos o alterar almacenes de certificados. Estas utilidades requieren aprobación manual en cualquier modo de autorización.
El filtro del agente clasifica por ejecutable, distingue alias conocidos de PowerShell/CMD, detecta subcomandos peligrosos de Git incluso con opciones globales y exige aprobación para evaluación/carga de scripts (`eval`, `source`, dot-sourcing), traps y cambios de entorno del shell en los cuatro shells. También exige revisión para asignaciones compuestas como `PATH+=...` y `$env:PATH += ...`, mutaciones de variables PowerShell mediante operadores y cmdlets (`Set-Variable`/`sv`, `New-Variable`/`nv`, `Clear-Variable`/`clv`, `Remove-Variable`/`rv`, `set`), y cambios Bash/WSL mediante `declare`, `typeset`, `readonly`, `local` y `enable`. Los cmdlets de escritura/borrado `Set-Item`, `New-Item`, `Remove-Item` y `Clear-Item` requieren revisión también con rutas de proveedor `Variable:` y `Env:`; `Get-Item`/`Get-Variable` de consulta se mantienen permitidos. PowerShell, WSL y Git Bash pueden cargar perfiles interactivos con alias o funciones redefinidos, por lo que los modos automático y por reglas requieren confirmación manual en esos shells. CMD se inicia con `/d` para desactivar AutoRun y `doskey` requiere revisión para reducir el riesgo de macros que sustituyan comandos. También exige revisión para configuración Git inline (`-c`, `--config-env`, `--exec-path`), wrappers (`env`, `command`, `nohup`, `xargs`, `busybox`, `time`, `timeout`) y `find -delete/-exec`. La lista sigue siendo heurística: no inspecciona ni interpreta perfiles personalizados y no sustituye un sandbox.

## Amenazas de portabilidad y sincronización

La transferencia local está implementada de forma inicial; existe el backend privado de cuentas y snapshots y el cliente Tauri ya tiene el login PKCE inicial. El cliente de sync y la página pública de estado aún no existen. Los controles actuales y los riesgos abiertos deben leerse por separado.

| Área | Control actual | Riesgo/residuo |
| --- | --- | --- |
| Exportación de claves | Consentimiento explícito, contraseña mínima, Argon2id con parámetros fijos y AES-256-GCM; el formato autentica el contenido. | Una contraseña débil o conocida permite recuperar las claves. El archivo cifrado sigue siendo un secreto. |
| Importación | Límite de 4 MiB, formato y versión estrictos, validación de perfiles/URLs, vista previa y aplicación desde backend nativo. | Se requiere ensayo manual en Windows y pruebas de fallos reales de Credential Manager. |
| Cambios de credenciales | Copia previa local cifrada cuando una importación cambia claves; rollback de operaciones de Credential Manager si falla una operación posterior. | Una falla del propio almacén durante rollback puede requerir recuperación manual desde la copia. Las preferencias del WebView se guardan después del backend y no forman una transacción común con Credential Manager. |
| Almacenamiento de copias | Directorio `transfer-backups` en la carpeta local de configuración. | No protege ante pérdida del equipo/usuario; las copias no tienen política automática de retención hoy. |

La API privada inicial de snapshots y los flujos de cuenta existen localmente; el despliegue todavía no existe. La sección siguiente describe los riesgos y controles aprobados antes de habilitar sync.

| Área | Control implementado en API local | Riesgo/residuo |
|---|---|---|
| Acceso a snapshots | Bearer opaco de 32 bytes; hash SHA-256 en PostgreSQL, token local en Credential Manager y comprobación por cuenta en cada lectura/escritura. | CI prueba las rutas de snapshots con PostgreSQL temporal y autenticación inyectada; falta integrar auth real, desplegar revocación y validar VPS. No exponer públicamente. |
| Datos aceptados | Schema v1 cerrado, AJV, máximo 256 KiB, IDs y endpoint validados; errores genéricos, sin logs de solicitud; JSONB contiene solo el allowlist. | El administrador del VPS puede leer estos metadatos; no hay E2EE. |
| Escrituras concurrentes | `ETag`/`If-Match`, idempotency key por cuenta y escritura transaccional. | CI verifica revisión, conflicto e idempotencia con PostgreSQL temporal. Las claves caducan a los 30 días; falta validar carga y crecimiento de tablas detrás de Caddy en el VPS. |
| Registro y PIN de correo | Argon2id para passwords; PIN de seis dígitos con HMAC keyed, expiración a cinco minutos, cinco intentos, consumo único y topes por cuenta; respuestas genéricas. Registro deshabilitado por defecto. | Límites persistentes por IP/ruta implementados y probados con PostgreSQL en CI. Falta validar IP reenviada por Caddy y comportamiento ante abuso coordinado. No exponer las rutas en Internet. La verificación no autentica ni crea sesión. |
| Login nativo | Página HTTPS externa; cookie `Secure`/`HttpOnly`/`SameSite=Strict`, token CSRF; listener efímero solo en `127.0.0.1`, state validado en tiempo constante, PKCE S256, canje HTTPS sin redirects y token en Credential Manager. Fastify confía en `X-Forwarded-For` solo desde loopback; una regresión verifica conexión directa falsificada frente a proxy local. | Cerrar sesión revoca el token actual en el servidor y borra la copia local. Sin red, la sesión remota puede seguir vigente hasta caducar. Gestión de otros dispositivos, operación VPS y límites detrás de Caddy real siguen pendientes. Mantener el backend apagado y no publicar. |
| Avisos de factor MFA | Outbox PostgreSQL escrito en la misma transacción que activa/desactiva TOTP o confirma rotación; trabajador concurrente seguro, clave idempotente Resend, reintentos limitados y retención de 30 días para resultados terminales. | El correo puede retrasarse o agotarse tras ocho intentos; falta validar Resend real y monitorizar avisos abandonados en VPS. No incluir códigos, direcciones IP, ubicación ni IDs de sesión en el mensaje. Mantener cuentas deshabilitadas hasta validar entrega y operación. |
| Borrado de cuenta | Solo bearer de cuenta verificada con login emitido hace menos de 10 minutos y confirmación literal; límite por IP/ruta y borrado SQL transaccional de `accounts` con cascada a snapshots, sesiones, desafíos, factores y avisos. El cliente limpia Credential Manager/estado sync, conserva preferencias y claves locales. | El borrado es irreversible y una respuesta de red perdida deja resultado ambiguo. El cliente avisa que compruebe el estado antes de repetir. Falta probar el caso de timeout, instalación Windows y despliegue VPS; ninguna otra cuenta puede verse afectada. |

| Amenaza | Control requerido en el diseño | Riesgo y condición de salida |
| --- | --- | --- |
| Compromiso o pérdida total del VPS | Acceso administrativo solo por SSH, minimizar secretos y publicar únicamente estado general; ejecutar el [runbook de incidentes](../runbooks/respuesta-incidentes.md) | El operador del host puede leer snapshots y secretos de servicio. La status page comparte el host y no existe copia fuera del VPS; no hay recuperación garantizada tras pérdida total. Servicio aún sin desplegar. |
| Archivo de exportación robado | Si incluye claves, cifrar el archivo con contraseña mediante un formato versionado y KDF resistente; rechazar exportación de claves sin cifrado. Importar validando todo antes de modificar el perfil. | Un atacante que obtenga el archivo y descifre su contraseña puede recuperar las claves. No describir el cifrado como impenetrable. |
| Snapshot de nube perdido por fallo o compromiso total del VPS | La sync es opcional y local-first; comunicar el riesgo y conservar configuración funcional en el dispositivo. | El propietario decidió no enviar copias fuera del VPS. La pérdida total del host puede borrar cuentas y snapshots; no se garantiza recuperación. Una futura copia en el mismo VPS no mitiga este evento. |
| Acceso entre cuentas | Cada lectura, escritura, restauración y borrado debe validar la identidad del servidor y filtrar por propietario en la capa de persistencia; probar intentos IDOR entre cuentas. | Un error de autorización puede exponer o reemplazar preferencias de otra cuenta. |
| Sustitución accidental por sync o repetición de solicitudes | Revisiones condicionales, claves de idempotencia, elección explícita ante conflicto, copia recuperable antes de reemplazar y validación de esquema/tamaño. | No aceptar last-write-wins silencioso. La recuperación no debe caducar automáticamente sin política acordada. |
| Secuestro de cuenta o abuso de recuperación | Login PKCE, callback loopback de un uso, lista/revocación de sesiones y rate limits. PIN separado por propósito, de seis dígitos, cinco minutos y cinco intentos; restablecer contraseña revoca todas las sesiones y no crea sesión ni altera MFA. TOTP cifra semillas con AES-256-GCM; limita cinco intentos por flow y diez desafíos por cuenta cada cinco minutos, compartidos entre flows/IP con clave HMAC derivada de la cuenta ya validada; impide replay en transacción; códigos de recuperación se consumen una vez. Passkeys exigen verificación de usuario, origen/RP exactos y reto de un uso; TOTP se pide después si está activo. La gestión usa ticket de un uso en fragmento URL y sesión web corta con CSRF; la emisión exige sesión de menos de diez minutos. Altas/bajas encolan avisos genéricos en la misma transacción; el outbox reintenta con idempotencia. Retirada administrativa requiere prueba independiente según el [runbook](../runbooks/recuperacion-cuenta.md). | Passkeys y sus avisos están detrás de flag y sin desplegar. Tests cubren validación, login passwordless, segundo factor TOTP, límites por flow/cuenta, sesión reciente, canje del ticket y contenido de correo; faltan pruebas con autenticadores reales, entrega Resend/despliegue, calibración operativa, recuperación, límites/Caddy, Google y validación VPS/Windows. El PIN no da sesión ni elimina factores. Si no queda prueba independiente, denegar la retirada. |
| Caída o suplantación de estado público | Servir contenido estático desde el VPS, separado del API, sin datos de usuarios ni diagnósticos de infraestructura sensibles; publicar cambios solo por operación administrativa protegida. | La página no informa de una caída total del VPS o de su red. |

El diseño, los criterios y las decisiones están en el [diseño formal](../designs/sincronizacion-preferencias-y-portabilidad.md), el [plan de implementación](../plans/sincronizacion-preferencias.md), [ADR-0020](../adr/0020-perfiles-y-sincronizacion-opcional.md), [ADR-0023](../adr/0023-servicio-de-sincronizacion.md) y [ADR-0024](../adr/0024-sin-copias-fuera-del-vps.md). La revisión administrativa y el reenrolamiento están implementados localmente, pero no deben operarse en producción hasta completar el ensayo VPS/Resend.
