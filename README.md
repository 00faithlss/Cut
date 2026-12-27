# Cut

**Replay instantáneo para Windows.** Cut graba en segundo plano los últimos momentos de tu pantalla o de una ventana. Cuando pasa algo que quieres conservar, pulsas **F9** y lo guarda en un MP4, sin salir del juego.

[**Descargar Cut para Windows x64**](https://github.com/00faithlss/Cut/releases/latest) · [Novedades](CHANGELOG.md) · [Reportar un problema](https://github.com/00faithlss/Cut/issues)

- Guarda de **15 segundos a 10 minutos** hacia atrás.
- El historial va **comprimido en memoria** y pasa solo al disco cuando es grande, para no ocupar tu RAM.
- **Liviano en la bandeja:** la ventana y la Biblioteca solo ocupan memoria mientras están abiertas.
- **Grabación manual** para partidas completas, sin detener el replay.
- **Mezclador de audio** con micrófono, aplicaciones y **pulsar para hablar**.
- Atajos con **cualquier combinación** de teclas, también del teclado numérico.
- En **español y en inglés**, según el idioma de Windows o el que elijas.
- Funciona en **Windows 10 desde la 1809** (incluidas LTSC 2019 y 2021) y en **Windows 11**.

> **Aviso de Windows.** El instalador no está firmado digitalmente, así que SmartScreen puede mostrar «Windows protegió su PC». Descárgalo solo desde el enlace de arriba. Cada versión incluye un archivo SHA-256 para comprobar la descarga. El instalador está en español y en inglés.

## Primeros pasos

1. Descarga y ejecuta `Cut-<versión>-Setup-x64.exe`. No hace falta instalar nada más: ni WebView2 ni el Visual C++ Redistributable.
2. Abre Cut. Empieza a capturar la pantalla principal desde el primer momento, y la primera vez un tutorial corto te muestra lo principal.
3. Pulsa **F9** o **Guardar clip**. Un tono breve confirma que el clip quedó guardado en `Videos\Cut`.

Para cambiar la fuente, la calidad o la duración, entra en **Clips**. Para cambiar dónde se guardan los clips o los pantallazos, usa **Clips → Carpeta de clips** y **Clips → Carpeta de pantallazos**. Para repetir el tutorial, entra en **Ajustes → Acerca de → Tutorial**.

## Atajos

Los atajos funcionan con Cut en segundo plano o en la bandeja, también dentro del juego. Para cambiarlos, haz clic en el atajo en **Ajustes → Atajos**. Pulsa Esc para cancelar.

Para encontrar cualquier otra opción, usa el buscador de **Ajustes** (Ctrl+F).

| Acción | Qué entradas acepta |
| --- | --- |
| **Guardar clip** (F9 por defecto) | Teclas y botones del mouse, solos o combinados, incluidos el teclado numérico y los laterales. |
| **Guardar clip corto** (opcional, se propone F10) | Teclas y botones del mouse, solos o combinados, incluidos el teclado numérico y los laterales. |
| **Grabación manual** (opcional, se propone F8) | Teclas y botones del mouse, solos o combinados, incluidos el teclado numérico y los laterales. |
| **Sacar pantallazo** (opcional, se propone F7) | Teclas y botones del mouse, solos o combinados, incluidos el teclado numérico y los laterales. |
| **Pulsar para hablar** (opcional) | Teclas y botones del mouse, solos o combinados, incluidos el teclado numérico y los laterales. |

- Mantén las teclas y los botones de la combinación juntos y suelta para asignarla.
- Con **pulsar para hablar** activo, tu voz entra al clip mientras mantienes el atajo. Puedes pulsar otras teclas o guardar un clip mientras hablas.
- **Guardar clip corto** guarda solo los últimos segundos que elijas, hasta la duración del replay.
- **Sacar pantallazo** guarda un PNG de la pantalla o la ventana elegida en **Clips**, a su tamaño original. La carpeta predeterminada es **Imágenes\Cut** y puedes cambiarla en **Clips → Carpeta de pantallazos**. También funciona con la captura en pausa.
- Si eliges una tecla que ya usa otro atajo, Cut te ofrece intercambiarlos o elegir otra.

## Calidad y duración

En **Clips** eliges:

- **Fuente:** pantalla completa o una ventana (ver [Ventana o pantalla completa](#ventana-o-pantalla-completa)).
- **Video:** de 720p a 2160p, de 30 a 120 FPS y de 10 a 80 Mb/s. La salida es 16:9; las fuentes 4:3 se estiran para llenar el cuadro.
- **Duración del replay:** 15 s, 30 s, 1, 2, 5 o 10 minutos.
- **Organizar por juego** crea una subcarpeta por juego y otra para el escritorio. Desactívalo para guardar los clips, las grabaciones manuales y los pantallazos directamente en las carpetas elegidas. Los archivos anteriores se quedan donde están.

Cut codifica por hardware con tu GPU. Si no lo consigue, usa el codificador de Windows por CPU, limitado a 1080p, 30 FPS y 20 Mb/s. La interfaz y el MP4 muestran siempre el perfil real.

En **Clips → Video y audio → Fotogramas** puedes ver cuántas imágenes nuevas recibe Cut por segundo durante la captura. Si eliges 90 FPS y la fuente entrega 60 imágenes nuevas por segundo, el archivo puede marcar 90 FPS porque Cut repite fotogramas.

### Cuánta memoria usa

El historial guarda el video ya comprimido, nunca imágenes sin comprimir. Lo que ocupa depende del bitrate y la duración. Con HEVC o AV1 ocupa cerca de la mitad:

| Duración | 20 Mb/s | 40 Mb/s | 80 Mb/s |
| --- | --- | --- | --- |
| 30 segundos | ~75 MB | ~150 MB | ~300 MB |
| 2 minutos | ~300 MB | ~600 MB | ~1,2 GB |
| 10 minutos | ~1,5 GB | ~3 GB | ~6 GB |

Son cifras aproximadas del video; el audio y la propia app suman algo más. La parte que sale de la ventana del replay se libera en cuanto ningún guardado la necesita.

En **Clips → Duración del replay → Guardar el historial en** eliges dónde vive. **Automático** (el valor por defecto) lo deja en memoria hasta unos 500 MB, que es lo más rápido, y lo pasa a archivos temporales en el disco por encima de eso. **Memoria** y **Disco** fijan uno de los dos. La calidad es la misma en los tres modos; los archivos temporales se borran solos.

Al pulsar F9 se guarda lo que haya en esa ventana: con 2 minutos elegidos, aproximadamente los dos últimos minutos, aunque Cut lleve horas abierto. El inicio se ajusta a un fotograma clave, así que puede añadir un instante más. Si acabas de abrir Cut, guarda lo que haya disponible. La captura sigue mientras se escribe el MP4.

### Lo que consume la app

Ahora la Biblioteca funciona como una ventana independiente, al igual que el editor. Junto con la ventana principal y el indicador de grabación, solo ocupa memoria mientras está abierta. Frente a la 0.6.0, en un equipo de prueba:

- Esperando un juego con la ventana cerrada, Cut usa cerca de un 90 % menos de memoria.
- Con el historial en el disco, un replay de 2 minutos usa cerca de un 60 % menos de RAM.
- En una partida de 35 minutos, la memoria se mantuvo estable y la CPU rondó el 1 %.

Los resultados cambian según el equipo, la GPU y el controlador. En **Ajustes → Telemetría** ves los del tuyo: el promedio y el pico de procesador, gráfica y memoria, y con qué juego o programa Cut consume más. Se guardan 30 días en tu PC, no se envían a ningún lado y puedes borrarlos o apagar la medición.

## Grabar una partida completa

**Captura → Iniciar grabación** graba desde ese momento hasta que la detengas. El replay sigue funcionando y puedes guardar clips mientras tanto.

- La grabación se escribe en la carpeta de clips, no en la RAM. Si queda menos de 1 GB libre, Cut la cierra y la guarda.
- Un punto rojo con el tiempo aparece en una esquina de la pantalla y no sale en el video. Puedes ocultarlo en **Ajustes → Grabación**.
- Para cambiar la fuente, la calidad o la duración del replay, detén antes la grabación. Si el equipo se apaga de golpe mientras grabas, esa grabación se pierde.

## Grabar solo con un juego abierto

Activa la opción en **Ajustes → Grabación** y el replay esperará apagado hasta que abras un juego. Al cerrarlo, se conserva dos minutos para que guardes lo último. Si Cut no reconoce un juego, agrégalo con **Añadir juego…**. Con la captura de una ventana se graba siempre.

## Pausar si no usas el PC

El replay se apaga tras 10 minutos sin teclado, mouse, sonido ni un juego abierto, y vuelve a grabar solo cuando regresas. Una grabación manual nunca se corta, y con la captura de una ventana se graba siempre. Desactívalo en **Ajustes → Grabación**.

## Biblioteca

La Biblioteca se abre en su propia ventana, desde la barra lateral o desde la bandeja, y no ocupa memoria mientras está cerrada. Para recorrer un clip pasando el mouse por su miniatura, activa **Ajustes → General → Vista previa al pasar el mouse**.

- **De un clip a otro.** Con un clip o un pantallazo abierto, las flechas izquierda y derecha pasan al anterior y al siguiente, en el orden de la lista. Mayús con las flechas retrocede o avanza 5 segundos; en **Recorte rápido** basta con las flechas.
- **Favoritos.** Marca la estrella de un clip o pulsa F. Puedes ver solo los favoritos.
- **Pantallazos.** Aparecen junto a los clips y tienen su propio filtro. Al abrir uno puedes recortarlo con R, copiar la imagen con Ctrl C o guardar el recorte como un PNG nuevo; el original no cambia.
- **Renombrar.** Desde el menú del clip o con F2; también cambia el nombre del archivo.
- **Copiar para Discord.** Deja en el portapapeles una copia de menos de 20 MB con la mejor imagen que entra en ese espacio. Los clips de más de 5:20 que no quepan necesitan un recorte antes. En **Recorte rápido** copia solo el tramo elegido, sin guardar un clip nuevo.
- **Límite de espacio.** En **Ajustes → Espacio** eliges entre 10 y 100 GB. Al guardar un clip y pasar el límite, los más antiguos van a la papelera. Los favoritos, los pantallazos y los videos que no son de Cut no se tocan.

## Teclado y mouse

Activa **Ajustes → Grabación → Mostrar teclado y mouse** y tus próximos clips mostrarán las teclas y los clics de la partida.

- **En todas partes.** Es la opción inicial: las teclas quedan en el video y se ven en cualquier programa. Elige antes la forma, el tamaño y la posición (arriba o abajo, a la izquierda, al centro o a la derecha) con la **Vista previa**, porque después no se pueden mover ni quitar.
- **Solo en Cut.** Las pulsaciones se guardan aparte dentro del MP4. Se ven en la Biblioteca, en el Editor, en lo que exportas y en **Copiar para Discord**, y en el Editor puedes moverlas o quitarlas. Si abres el MP4 original en otro programa no aparecen.
- **Clips anteriores.** El cambio se aplica a lo que grabes desde entonces. Para que un clip guardado con **Solo en Cut** las muestre en todas partes, expórtalo desde el Editor.
- **Qué se registra.** Solo con el juego delante, y solo Esc, 1 a 5, Tab, Bloq Mayús, Shift, Ctrl, Alt, espacio, las letras Q W E R T A S D F G Z X C V B y los botones del mouse. Lo que escribas con esas teclas en el chat del juego también se vería. Está apagado hasta que lo actives.

## Audio

- **Mezclador.** En **Captura** ves cada fuente con su interruptor para incluirla en el clip y su volumen. Cut recuerda ambos por fuente.
  - Si Windows permite iniciar la captura por aplicación, cada aplicación aparece al emitir sonido y se oculta al cerrarse o tras tres segundos de silencio.
  - Si esa captura no está disponible, **Audio del sistema** reúne lo que suena en la salida predeterminada. Para separar el juego y Discord, envía cada uno a una salida distinta desde sus ajustes o los de Windows y activa esas salidas en el mezclador de Cut. Si seleccionas la salida predeterminada por su nombre, Cut la graba una sola vez. El micrófono sigue siendo una fuente aparte.
- **Micrófono.** Tiene su propia pista. En **Ajustes → Micrófono** eliges el dispositivo, el volumen de grabación y las opciones **Mono**, **Silenciar** y **Supresión** de ruido. Pulsa **Escucharme** para oír tu voz mientras ajustas el micrófono, incluso con la captura en pausa.
- **Pistas del MP4.** En **Clips → Pistas de audio**:
  - **Una pista (mezcla):** todo lo incluido en una sola pista AAC.
  - **Varias pistas:** la mezcla más una pista por fuente de sonido incluida, útil para editar después. Solo la mezcla suena por defecto, para no oír el audio duplicado.

## Ventana o pantalla completa

| | Pantalla completa | Una ventana |
| --- | --- | --- |
| Windows 10 / LTSC | ✅ | ❌ |
| Windows 11 | ✅ | ✅ sin borde, si Windows lo permite |
| Borde amarillo de Windows | Nunca | No; Cut no inicia la captura si no puede evitarlo |

**Pantalla completa** es la opción recomendada en Windows 10, y la que nunca muestra el borde amarillo. La captura de una ventana necesita Windows 11. Si otra aplicación captura la misma ventana, Windows puede mostrar su propio indicador.

## Compatibilidad

| Función | Requisito |
| --- | --- |
| Cut | Windows 10 1809 o posterior de 64 bits (incluidas LTSC 2019 y 2021) o Windows 11 (también LTSC 2024) |
| Capturar pantalla completa | GPU compatible con Direct3D 11 |
| Codificar por hardware | GPU con codificador H.264; si no, se usa la CPU hasta 1080p/30 FPS |
| Grabar en HEVC o AV1 | GPU que codifique ese formato. HEVC se reproduce en Cut con la GPU; AV1 necesita que Windows pueda reproducirlo |
| Capturar una ventana | Windows 11 |
| Audio separado por aplicación | Depende de que WASAPI pueda abrir una captura por proceso en el equipo |

Las ediciones LTSB 2015/2016, las primeras versiones de Windows 10 y Windows de 32 bits no son compatibles. El funcionamiento depende también de la GPU y sus controladores; no se han probado todas las combinaciones.

## Bandeja, actualizaciones y desinstalación

- **Cerrar la ventana** deja Cut capturando en la bandeja y libera la memoria de la interfaz. Desde su menú puedes abrir Cut o la **Biblioteca**, pausar o reanudar la captura, guardar un clip, iniciar una grabación o **Salir de Cut**. Al iniciar con Windows, Cut arranca directo en la bandeja. Si prefieres que la X minimice la ventana, activa **Ajustes → General → Minimizar al cerrar**.
- **Editor.** Abre **Editor** desde la barra lateral para recortar un MP4 en su propia ventana. Puedes agregar más videos y audio, escribir textos sobre la imagen, acercarla con zoom, poner un fragmento en cámara lenta o acelerarlo, moverlo, duplicarlo, congelar la imagen, ajustar el color, elegir cómo se ven el teclado y el mouse, revisar el montaje a pantalla completa y exportar mientras Cut sigue capturando. Tu trabajo se guarda solo y sigue ahí al volver a abrir el clip. Pulsa `?` en el Editor para ver sus atajos.
- **Actualizaciones.** Cut busca versiones nuevas al iniciar y cada seis horas; también puedes buscarlas desde **Más**, abajo en la barra lateral, o en **Ajustes → Acerca de**. Cierra Cut Editor antes de instalar. Al aceptar, Cut descarga y verifica el instalador, espera a que terminen los clips pendientes, se actualiza y vuelve a abrirse. Después de cada actualización, una presentación te muestra lo más importante y cómo usarlo; puedes volver a abrirla en **Novedades**.
- **Registros.** En **Ajustes → Registros** ves qué hizo Cut en los últimos 14 días, con filtros para los avisos y errores y un buscador. Se quedan en tu PC. Si reportas un problema, copia desde ahí las líneas de ese momento.
- **Desinstalar.** Usa antes **Salir de Cut** en la bandeja. La desinstalación conserva tus clips y los ajustes del mezclador.

En **Ajustes** también puedes iniciar Cut con Windows, capturar el cursor, apagar los sonidos al guardar clips y pantallazos y elegir el tema oscuro, claro o el del sistema. Los tiburones del fondo se pueden pausar y se detienen solos al minimizar Cut.

Cut empieza en español si Windows está en español, y en inglés con cualquier otro idioma. Si en el instalador eliges uno distinto, empieza en ese. Puedes cambiarlo en **Ajustes → General → Idioma**. Si el Editor está abierto, toma el cambio la próxima vez que lo abras. Los registros se guardan siempre en español.

## Preguntas frecuentes

**¿Por qué no puedo capturar una ventana?** En Windows 10 y LTSC no está disponible: usa **Pantalla completa**. En Windows 11, Cut no inicia la captura de una ventana si Windows no le permite hacerlo sin el borde amarillo.

**¿Por qué no veo cada aplicación en el mezclador?** Cuando Windows no puede iniciar la captura por proceso, el mezclador ofrece las salidas de audio. Cada salida reúne todas las aplicaciones que suenan por ella; con **Varias pistas** puedes editar cada salida seleccionada y el micrófono por separado.

**¿Por qué un clip antiguo se ve lavado en VLC?** Desde 0.3.0, Cut indica en el MP4 cómo interpretar los colores para que los reproductores los muestren bien. Los clips guardados antes no cambian. El contenido HDR no está validado.

**¿Cut gasta mucha memoria?** Depende de la duración y el bitrate que elijas (ver [Cuánta memoria usa](#cuánta-memoria-usa)). Para reducirla, elige **Disco** en **Guardar el historial en**, o baja la duración o el bitrate. Cerrar la ventana y la Biblioteca también libera memoria.

## Compilar desde el código

Necesitas Rust estable con la toolchain MSVC y el SDK de Windows (Visual Studio Build Tools). `rust-toolchain.toml` elige la toolchain automáticamente.

```powershell
./scripts/get-fonts.ps1            # una vez: fuentes de la interfaz (licencia SIL OFL)
./scripts/build-windows.ps1 -Release
./target/release/Cut.exe
```

`Cut.exe` funciona solo, sin DLL al lado. Para crear el instalador, instala Inno Setup 6.3 o posterior y ejecuta `./scripts/build-installer.ps1` desde PowerShell 7. El resultado queda en `target/installer/`.

### Cómo funciona

- **Interfaz:** nativa en Rust con [GPUI](https://www.gpui.rs/), sin navegador incrustado.
- **Captura:** DXGI Desktop Duplication para el monitor y Windows Graphics Capture para ventanas.
- **Video:** Direct3D 11 escala y convierte a NV12 BT.709 de rango limitado en la GPU. Media Foundation codifica a H.264, HEVC o AV1 por hardware o, como respaldo, con el [codificador H.264 de Windows](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder) por CPU. El rango, las primarias y la transferencia se declaran en el MP4.
- **Audio:** WASAPI, con [loopback por proceso](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/) cuando se puede abrir y [loopback del sistema](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording) como respaldo.
- **Procesos:** un proceso de fondo sin interfaz captura, escucha los atajos y vive en la bandeja. La ventana principal, la Biblioteca y el indicador de grabación son procesos aparte que solo existen mientras están abiertos.
- **Replay:** video y AAC comprimidos dentro de una ventana móvil, en memoria o en archivos temporales en el disco según el ajuste.
- **Biblioteca:** el reproductor decodifica el video en la ventana donde lo abres. Cut guarda las miniaturas en disco y usa procesos auxiliares para generar las que faltan, mostrar vistas previas al pasar el mouse y exportar recortes.

Los límites de compatibilidad vienen de las APIs de Microsoft para [capturar ventanas](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow) y [controlar el cursor](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.iscursorcaptureenabled). La interfaz necesita además DirectWrite de Windows 10 Creators Update o posterior.

## Licencia

Cut se distribuye bajo la [Licencia Pública General de GNU, versión 3](LICENSE) (`GPL-3.0-only`).

Las fuentes y los iconos de terceros conservan sus [licencias originales](assets/licenses/). La licencia también está en **Ajustes → Acerca de → Licencia**.
