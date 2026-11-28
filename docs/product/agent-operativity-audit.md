# Auditoría de operatividad del agente

## Seguimiento: comandos de solo lectura en PowerShell

El agente podía responder en chat y preparar planes, pero el control de seguridad rechazaba todas las órdenes automáticas de PowerShell debido a los perfiles interactivos. Esto impedía completar consultas sencillas, como listar imágenes. La política ahora permite únicamente `Get-Location` y `Get-ChildItem` de `Microsoft.PowerShell.Management`, calificados para no resolver alias o funciones; los parámetros de variables de salida están excluidos y las reglas siguen exigiendo coincidencia exacta. Otros comandos requieren revisión. Los cambios de archivos siempre esperan aprobación. Hay regresiones Rust/UI; falta una ejecución de extremo a extremo desde la app instalada con FreeLLMAPI.

- Fecha: 27-11-2026
- Alcance: petición → contexto → plan → ejecución → resultado.
- Estado: ciclo acotado de observación y replanificación implementado; pendiente validarlo desde la app con proveedores reales y en los cuatro shells instalados.

## Cómo funciona

1. La interfaz envía la petición, el shell activo, la salida reciente de esa terminal, el proyecto seleccionado, archivos adjuntos y, si se eligió, el diff Git.
2. El backend reúne hasta diez archivos de texto del proyecto y valida el JSON que devuelve el proveedor.
3. El agente presenta como máximo ocho acciones. Los comandos se envían al shell activo; los cambios estructurados de archivo quedan asociados a la raíz del proyecto y requieren aplicación explícita.
4. Tras un comando exitoso o un archivo aplicado con aprobación, la interfaz vuelve a planificar con la acción, el resultado y hasta 1.000 caracteres de salida reciente. Este historial se envía al proveedor configurado como dato no confiable y solo permanece en memoria durante el ciclo; no se guarda en disco.
5. El ciclo se detiene ante error, código distinto de cero, finalización desconocida, aclaración o cancelación. Como máximo ejecuta ocho acciones exitosas por petición; los cambios de archivo siempre esperan aprobación y backup.
6. Para tareas que dependen de la carpeta de trabajo, el prompt diferencia el proyecto seleccionado del directorio actual de la terminal. El modelo recibe los comandos correctos para consultarlo: `Get-Location` (PowerShell), `cd` (CMD) y `pwd` (WSL/Git Bash); debe esperar esa salida antes de construir rutas dependientes.
7. El modo inicial es **Revisión**: preparar el plan no ejecuta comandos hasta pulsar «Aprobar y ejecutar». Los modos **Por reglas** y **Automático** ejecutan únicamente los comandos permitidos; en PowerShell se habilitan solo `Get-Location` y `Get-ChildItem` calificados para consultas de lectura, mientras otros comandos y los de WSL/Git Bash requieren confirmación. Cada cambio de archivo conserva su aprobación explícita. La interfaz comunica ese siguiente paso y que el proyecto es opcional para trabajar desde la terminal activa.

## Hallazgos y resolución

### Alta — el proveedor podía devolver un plan con formato incompatible

**Reproducido el 28-11-2026:** en la app instalada, FreeLLMAPI pudo preparar el turno pero el plan fue rechazado con «El plan del modelo no coincide con el formato esperado»; no se ejecutó ningún comando ni se enumeraron imágenes.

**Corregido en el backend:** ante un fallo de parseo/validación del esquema, Laural vuelve a solicitar el plan una sola vez, incluyendo en el prompt del sistema una instrucción más explícita para devolver exclusivamente el objeto JSON requerido y conservar la tarea original. No reenvía el texto mal formado del modelo. La segunda respuesta pasa por el mismo parser; si también falla, se conserva el error y no se ejecuta ninguna acción. Los rechazos posteriores de seguridad (acciones repetidas o alcance de archivos) no se reintentan.

Una regresión usa un servidor local efímero y comprueba éxito inicial, recuperación tras respuesta mal formada, límite de una reparación y rechazo final. Falta repetir la interacción en la app instalada con el proveedor real; el test simulado no demuestra que un proveedor concreto responda correctamente al segundo intento.

### Alta — la finalización del agente dependía de marcadores frágiles del shell

La integración anterior no disponía de un contrato de finalización verificable para todos los shells. CMD emitía `OSC 133;D` sin código; confiar en marcadores de prompt estándar también permitía confundir la salida de un comando con el fin de la acción del agente.

**Resuelto:** las órdenes del agente en PowerShell, CMD, WSL y Git Bash terminan con una marca OSC 777 que contiene el código de salida y un UUID aleatorio por ejecución. La interfaz valida el formato, el identificador y el código numérico; ignora las marcas estándar de prompt mientras espera esa respuesta y usa el timeout como resultado desconocido.

La marca aleatoria evita que una salida anterior o emitida por el propio comando se confunda con la finalización real. CMD puede reflejar literalmente `%ERRORLEVEL%` al repetir la orden, pero esa marca no contiene el UUID esperado y se ignora.

### Alta — el plan no podía pedir una aclaración

El contrato exigía entre una y ocho acciones. Ante una petición ambigua, el modelo debía adivinar o producir un plan inválido.

**Resuelto:** el contrato admite `clarifyingQuestion` con una lista de acciones vacía, y rechaza planes que mezclen una pregunta con acciones ejecutables. La interfaz muestra la pregunta y conserva la petición original; al responder, vuelve a enviar petición, pregunta y respuesta juntas. Cambiar al modo Chat o borrar el historial descarta la aclaración pendiente.

### Media — el plan no priorizaba explícitamente la petición exacta

Las instrucciones ya aislaban el contexto no confiable y limitaban el shell, pero no prohibían claramente las mejoras ajenas al objetivo ni las suposiciones sobre archivos que no se habían leído.

**Resuelto:** las instrucciones ahora requieren identificar el resultado pedido, limitarse a acciones necesarias, no inventar contenido de archivos y preguntar antes de adivinar información imprescindible.

### Media — el plan podía confundir una orden ejecutada con un objetivo verificado

Un código de salida satisfactorio confirma que el shell terminó correctamente, pero no necesariamente que el resultado pedido se haya conseguido.

**Mejorado:** el planificador debe usar una acción mínima para consultas, inspeccionar solo el estado que no esté ya en contexto y verificar cambios con evidencia suficiente, sin añadir comprobaciones redundantes a consultas simples. Esta indicación guía al modelo; la app no verifica automáticamente que cada objetivo esté cumplido.

El prompt también separa la raíz del proyecto (límite de `write_file`) del directorio de trabajo real del shell. Si una tarea depende de la carpeta actual y no aparece claramente en el contexto, el agente debe consultarla primero con sintaxis propia del shell y esperar la salida antes de usarla.

## Límites que siguen abiertos

- **La finalización depende del modelo:** Laural muestra el resumen de finalización junto con el resultado recibido, pero no demuestra que el objetivo externo esté realmente conseguido. El modelo puede equivocarse al interpretar una salida.
- **Sin reintento automático:** un error detiene el ciclo. El usuario puede revisar el resultado y pedir una corrección explícita; el modelo no vuelve a ejecutar por sí solo una acción fallida.
- **Límite por petición:** después de ocho acciones el ciclo se pausa y hace falta una nueva petición del usuario.
- **Contexto parcial:** el escaneo del proyecto proporciona como máximo diez archivos y tiene límites de tamaño y profundidad. La petición debe adjuntar los archivos importantes si no aparecen en el contexto; el modelo ya no debe tratarlos como leídos.
- **Cambios de archivo:** incluso en modos automáticos, las acciones `write_file` siguen requiriendo revisión y aplicación explícitas. Esto evita aplicar contenido generado sin confirmar.
- **Validación real:** las pruebas locales cubren el contrato, el estado de la interfaz, los cuatro shells y el ciclo observable; no sustituyen una comprobación manual con un proveedor real en cada shell.
- **Acceso visual durante esta revisión:** la aplicación instalada figuró cerrada y el controlador de ventanas no pudo iniciarla. Por ello no se observó el plan real ni se comprobó si el bloqueo denunciado procede del proveedor, de los permisos guardados o de la notificación de finalización del shell.

## Pruebas

- `providers.rs` se clasifica como **Crítico**: las regresiones verifican pregunta/finalización válidas, estados incoherentes, límites del historial, rechazo de acciones repetidas y pautas de inspección, verificación y ubicación del shell del planificador.
- `lib.rs` se clasifica como **Crítico**: las regresiones verifican el código de salida y el token para los cuatro shells admitidos, además del rechazo de tokens inválidos.
- `TerminalPane.tsx` se clasifica como **Crítico**: las regresiones aceptan una marca OSC 777 numérica válida y rechazan códigos mal formados.
- `App.tsx` se clasifica como **Estándar**: las regresiones verifican que el turno de aclaración conserve el objetivo original, que no se replanifique antes del token correcto, que la salida y el código exitoso entren en la siguiente decisión, que un código distinto de cero no provoque otra planificación ni ejecución y muestre el motivo de parada, y que cancelar durante un comando impida continuar.

Validación local de esta revisión: UI 294/294; cobertura UI 92,24 % de líneas, con `App.tsx` en 83,08 % y `TerminalPane.tsx` en 100 % de líneas y ramas. La política 100/80/0 pasa: 11 archivos Críticos al 100/100, 14 Estándar con al menos 80 % de líneas y 8 Triviales excluidos. Rust: 268 pruebas pasadas y 2 manuales ignoradas; `cargo fmt --check` pasa. Windows/MSVC no genera cobertura local de Rust; CI del commit anterior `a3e4ebb` pasó los gates de líneas y ramas, y esta modificación los vuelve a ejecutar. La compilación UI, el gate 100/80/0 y `git diff --check` pasaron en la revisión anterior; esta revisión solo modifica el prompt del backend y su regresión Rust. No hay proveedor local escuchando en Ollama, LM Studio ni el puerto FreeLLMAPI configurado, así que no se pudo probar la conversación real.

### Actualización de interfaz — 27-11-2026

- `App.tsx` (Estándar) ahora explica la espera según modo y shell: Revisión pide «Aprobar y ejecutar»; los perfiles de PowerShell/WSL/Git Bash requieren confirmación manual incluso en modo automático; los cambios de archivo requieren «Aplicar cambio». La pausa por autorización usa un mensaje neutral que invita a revisar el estado de la acción.
- La portada del agente ya no exige erróneamente abrir proyecto para usar la terminal activa.
- UI: 314/314; 92,64 % líneas y 87,24 % ramas globales; `App.tsx` 83,65 % de líneas. Gate 100/80/0: 12 Críticos 100/100, 14 Estándar ≥80 % y ocho Triviales excluidos. Build y bundle pasan.
- FreeLLMAPI (`127.0.0.1:31415`) está escuchando, pero no se transmitió una petición real. La aplicación instalada no pudo abrirse en esta sesión, por lo que sigue pendiente verificar un turno real de agente y el código de salida reportado por el shell.

### Corrección del formato del plan — 28-11-2026

- La reproducción desde la app instalada envió «Dime qué imágenes hay en este proyecto» con FreeLLMAPI y recibió «El plan del modelo no coincide con el formato esperado»; no se ejecutó ninguna acción. El planificador ahora realiza una única reparación con instrucciones JSON más estrictas y valida la segunda respuesta con el parser existente. Dos respuestas inválidas siguen terminando sin acciones.
- La regresión de servidor local cubre la respuesta válida inicial, la recuperación, la conservación de la petición, el refuerzo del segundo prompt y el rechazo después de un solo reintento. Rust: 272 pasadas y 2 pruebas manuales ignoradas. UI: 314/314; 92,37 % de líneas globales; `App.tsx` Estándar: 83,04 % de líneas. Gate 100/80/0: 12 Críticos 100/100, 14 Estándar ≥80 % y 8 Triviales excluidos. Build, formato y `git diff --check` pasan. `cargo llvm-cov` ejecuta la suite, pero Windows/MSVC no produce perfiles locales; la opción `--branch` requiere nightly. Falta repetir el turno con FreeLLMAPI en la app construida con esta corrección.

La cobertura integral por archivo se mide con la política 100/80/0 del proyecto; Windows/MSVC ejecuta Cargo pero no genera los perfiles `llvm-cov`, por lo que la cobertura Rust debe confirmarse en CI Linux.

## Siguiente trabajo

Validar en Windows una tarea inocua de varios pasos con un proveedor local y otro OpenAI-compatible, en PowerShell, CMD, WSL y Git Bash. Confirmar pausa por ocho acciones, cancelación durante replanificación y que los cambios de archivo siguen pidiendo aprobación.
