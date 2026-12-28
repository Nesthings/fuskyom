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
