# fuskyom-crt (prototipo)

Está integrado en el repo como `crates/fuskyom-crt` (workspace). Tras
`cargo build --release --workspace`, `fuskyom --crt [carpeta_de_musica]` abre
la ventana CRT; `fuskyom-crt` también se puede usar suelto con cualquier TUI.

Host con efecto **CRT** para fuskyom (sirve para cualquier TUI). Lanza fuskyom
dentro de un PTY, emula la terminal con `vt100` y dibuja el resultado en una
ventana propia (eframe/egui) con un postproceso estilo *cool-retro-term*:
curvatura de pantalla, scanlines, bloom/fósforo, aberración cromática, ruido,
parpadeo, viñeta, persistencia y tinte de fósforo (ámbar / verde / blanco / color).

Todo es código propio (MIT): no se usa ni se copia nada de cool-retro-term
(GPL-3.0).

## Uso

```bash
# ventana CRT (lanza fuskyom con la carpeta de música)
fuskyom-crt --bin /ruta/a/fuskyom -- "/ruta/a/mi/musica"

# sin ventana: renderiza una captura PNG (útil en SSH/CI/tests)
fuskyom-crt --headless --out /tmp/fuskyom-crt.png \
  --cols 112 --rows 34 --wait 1.8 --keys '\r' \
  --bin /ruta/a/fuskyom -- "/ruta/a/mi/musica"

# opciones
--phosphor amber|green|white|color   --font-px 18   --no-crt
```

Dentro de la ventana hay un panel flotante **CRT** con botones de fósforo y
sliders (curvatura, scanlines, bloom, croma, ruido, parpadeo, viñeta,
persistencia, tinte, brillo, tamaño de fuente). La ventana se puede redimensionar:
el PTY se ajusta (TIOCSWINSZ / ConPTY) y fuskyom repinta.

## Atajos y arranque sin consola

- `F10`: mostrar/ocultar el panel CRT (al cerrarlo con la X queda un botón
  `CRT (F10)`).
- `F11`: pantalla completa; `--fullscreen` al arrancar.
- En Windows release el binario es GUI (`windows_subsystem = "windows"`): se
  puede abrir `fuskyom-crt.exe` directamente sin ventana de consola; el hijo
  `fuskyom.exe` se busca junto al ejecutable.

## Estilos (presets)

`--style "IBM 3278|Apple II|Commodore 64|IBM 5151|Macintosh|DEC VT100|Trinitron|Futuristic|Off"`
o `--curvature 0.14`; también combo y slider en el panel CRT. el panel CRT escribe
`<config>/fuskyom/crt_style.txt` y `crt_curvature.txt`; el host los relee y los
aplica. (Los ajustes CRT ya no se muestran en 9 → Options de fuskyom.)
`F11` / botón / `--fullscreen` alternan pantalla completa.

Glifos: DejaVu Sans Mono no trae emojis; `render.rs::substitute_glyph` cambia
📁→▣ y 🎵/♪→♪ (y ✅✓, ❌✗, ⭐★, ❤♥) para no perder iconos ni dibujar cuadros
.notdef. Lo que tampoco exista en el fallback DejaVu Sans se deja en blanco.

## Cómo está hecho

- `src/session.rs`: `portable-pty` (pty Unix / ConPTY en Windows) + hilo lector
  que alimenta un `vt100::Parser`.
- `src/render.rs`: rasteriza las celdas con `fontdue` (DejaVu Sans Mono Regular
  y Bold embebidas) a un framebuffer RGB y aplica el CRT en CPU: distorsión
  barrel, 3 muestras con desplazamiento radial para RGB, scanlines, glow por
  downsample+blur, viñeta, ruido LCG, flicker, persistencia de fósforo y tinte.
- `src/main.rs`: CLI, modo headless (PNG) y app eframe/egui; teclado
  (texto, Ctrl+letra, flechas, F1–F12…) → bytes al PTY.

Es un prototipo deliberadamente **sin GPU en el shader**: el CRT va en CPU para
validar el concepto rápido y poder capturar frames sin ventana. La fase
siguiente natural es mover el postproceso a un fragment shader WGSL (wgpu) y
reemplazar el rasterizado de glifos por un atlas en GPU; la interfaz de
`TermRenderer::apply_crt` ya está aislada para ese cambio.

## Estado / limitaciones

- Windows: `portable-pty` usa ConPTY y el código no tiene nada específico de
  Linux; falta probar el binario en Windows.
- No implementa mouse, selección/copiar, scrollback visible, IME ni pegado
  (se enviarán como texto si el portapapeles del SO lo entrega egui).
- El cursor se dibuja invirtiendo la celda (bloque).
- Rendimiento del CRT en CPU: ~1.1 MP por frame a 30 fps; puede bajar FPS en
  equipos lentos (bajar `--font-px` reduce la resolución lógica).

## Rendimiento medido (equipo de desarrollo, CPU)

- 671×693 px: `apply_crt` ~33–40 ms/frame (~25 fps de CPU, multihilo ≤8).
- 1232×714 px: ~200 ms/frame en headless (~5 fps, aceptable para capturas).
- En un escritorio real los sliders permiten bajar `bloom`/resolución; el
  siguiente paso (wgpu/WGSL) lo saca de CPU.

## ConPTY en Windows: handles del hijo

`portable-pty 0.9` lanza al hijo con `STARTF_USESTDHANDLES` y los tres handles
en `INVALID_HANDLE_VALUE`. En ConPTY eso puede deixar al hijo con handles de
consola inválidos (crossterm no obtiene el tamaño y fuskyom muere en silencio;
pantalla negra con sólo el cursor). El crate está vendorizado en
`crates/vendor/portable-pty` con dos parches en `src/win/psuedocon.rs`:
- `hStdInput/hStdOutput/hStdError = NULL` (el pseudoconsole rellena los
  handles de consola del hijo).
- flags de `CreatePseudoConsole` en `0` (se quita `PSEUDOCONSOLE_WIN32_INPUT_MODE`,
  que esperaba entrada en win32-input-mode y rompía las teclas ANSI).

Diagnóstico: `fuskyom-crt` escribe `%TEMP%\fuskyom-crt.log` (OS, spawn, bytes
recibidos, primeros bytes, salida del hijo). Si el hijo termina o no llega
nada en 3 s, la ventana muestra un aviso con el final de
`%TEMP%\fuskyom-stderr.log`.
