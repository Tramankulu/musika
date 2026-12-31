//! Dibujo del disco y del fondo, y escritura de PNG sin dependencias externas.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

pub type Rgb = (u8, u8, u8);

fn crc32(tabla: &[u32; 256], crc: u32, datos: &[u8]) -> u32 {
    let mut c = crc;
    for &b in datos {
        c = tabla[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c
}

fn tabla_crc() -> [u32; 256] {
    let mut t = [0u32; 256];
    for (n, e) in t.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *e = c;
    }
    t
}

fn trozo<W: Write>(w: &mut W, t: &[u32; 256], tipo: &[u8; 4], datos: &[u8]) -> std::io::Result<()> {
    w.write_all(&(datos.len() as u32).to_be_bytes())?;
    w.write_all(tipo)?;
    w.write_all(datos)?;
    let crc = crc32(t, crc32(t, 0xFFFF_FFFF, tipo), datos) ^ 0xFFFF_FFFF;
    w.write_all(&crc.to_be_bytes())
}

/// Escribe un PNG RGBA de 8 bits (deflate sin comprimir: simple y suficiente
/// para un archivo temporal).
pub fn escribir_png(ruta: &Path, ancho: usize, alto: usize, rgba: &[u8]) -> std::io::Result<()> {
    assert_eq!(rgba.len(), ancho * alto * 4);
    let t = tabla_crc();
    let mut w = BufWriter::new(File::create(ruta)?);
    w.write_all(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])?;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(ancho as u32).to_be_bytes());
    ihdr.extend_from_slice(&(alto as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    trozo(&mut w, &t, b"IHDR", &ihdr)?;

    // Datos crudos: cada fila precedida del byte de filtro 0.
    let fila = ancho * 4;
    let mut crudo = Vec::with_capacity((fila + 1) * alto);
    for y in 0..alto {
        crudo.push(0);
        crudo.extend_from_slice(&rgba[y * fila..(y + 1) * fila]);
    }

    // zlib con bloques "stored".
    let mut z = Vec::with_capacity(crudo.len() + crudo.len() / 65535 * 5 + 16);
    z.extend_from_slice(&[0x78, 0x01]);
    let mut bloques = crudo.chunks(65535).peekable();
    while let Some(b) = bloques.next() {
        z.push(if bloques.peek().is_none() { 1 } else { 0 });
        let n = b.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for parte in crudo.chunks(5552) {
        for &x in parte {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    trozo(&mut w, &t, b"IDAT", &z)?;
    trozo(&mut w, &t, b"IEND", &[])?;
    w.flush()
}

/// Escribe una imagen PGM de 16 bits (un mapa de coordenadas para el filtro remap).
pub fn escribir_pgm16(ruta: &Path, ancho: usize, alto: usize, datos: &[u16]) -> std::io::Result<()> {
    assert_eq!(datos.len(), ancho * alto);
    let mut w = BufWriter::new(File::create(ruta)?);
    write!(w, "P5\n{ancho} {alto}\n65535\n")?;
    for v in datos {
        w.write_all(&v.to_be_bytes())?;
    }
    w.flush()
}

/// Radio de la etiqueta central respecto al radio del disco.
pub const R_ETIQUETA: f64 = 0.36;
/// Radio del agujero central respecto al radio del disco.
pub const R_AGUJERO: f64 = 0.018;
/// Radio del plato (lo que asoma bajo el disco) respecto al radio del disco.
pub const R_PLATO: f64 = 1.04;

use std::f64::consts::PI;

fn mezcla(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Valor pseudoaleatorio estable en 0..1.
fn azar(n: f64) -> f64 {
    let v = (n * 12.9898).sin() * 43758.5453;
    v - v.floor()
}

/// Reflejo de la luz sobre los surcos: dos haces opuestos y otros dos más débiles.
fn reflejo(ang: f64) -> f64 {
    let lobulo = |centro: f64, ancho: f64| {
        let x = (ang - centro).rem_euclid(PI);
        let d = x.min(PI - x);
        (-(d / ancho).powi(2)).exp()
    };
    0.50 * lobulo(-0.75, 0.13) + 0.16 * lobulo(-0.75, 0.42) + 0.14 * lobulo(0.95, 0.10) + 0.05 * lobulo(0.95, 0.35)
}

/// Cuánto refleja la luz cada zona del disco (0..1). `r` normalizado 0..1.
fn reflectancia(r: f64, radio_px: f64) -> f64 {
    if r > 0.988 {
        0.55 // canto
    } else if r > 0.955 {
        0.45 // borde liso de entrada
    } else if r > R_ETIQUETA + 0.04 {
        if es_separador(r) { 0.75 } else { 0.25 + 0.75 * surco(r, radio_px) }
    } else if r > R_ETIQUETA {
        0.6 // zona lisa junto a la etiqueta
    } else {
        0.12 // papel
    }
}

/// Cada surco refleja un poco distinto, de ahí el brillo estriado.
fn surco(r: f64, radio_px: f64) -> f64 {
    azar((r * radio_px * 0.85).floor())
}

fn es_separador(r: f64) -> bool {
    [0.53, 0.69, 0.84].iter().any(|&p| (r - p).abs() < 0.0035)
}

/// Color (r,g,b,alfa) del disco en un punto. `r` normalizado 0..1, `ang` en radianes.
/// `luz` es la parte del reflejo que va pintada en el propio disco.
fn muestra_disco(r: f64, ang: f64, radio_px: f64, color: Rgb, luz: f64) -> [f64; 4] {
    if r > 1.0 || r < R_AGUJERO {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let brillo = 255.0 * reflejo(ang) * reflectancia(r, radio_px) * luz;
    if r > R_ETIQUETA {
        let base = if r > 0.988 {
            34.0
        } else if r > 0.955 {
            11.0
        } else if r <= R_ETIQUETA + 0.04 {
            9.0
        } else if es_separador(r) {
            6.0
        } else {
            8.0 + 9.0 * surco(r, radio_px)
        };
        let v = base + brillo;
        return [v, v, v * 1.05 + 1.0, 255.0];
    }
    // Etiqueta de papel.
    let mut tono = mezcla(1.08, 0.88, r / R_ETIQUETA);
    if (r - R_ETIQUETA * 0.93).abs() < 0.0035 || (r - R_ETIQUETA * 0.22).abs() < 0.0025 {
        tono *= 0.74;
    }
    if r < R_AGUJERO + 0.007 {
        tono *= 0.6;
    }
    [color.0 as f64 * tono + brillo, color.1 as f64 * tono + brillo, color.2 as f64 * tono + brillo, 255.0]
}

/// La luz que se refleja en el disco, como capa blanca translúcida. Va aparte
/// porque en un tocadiscos el disco gira y el reflejo se queda quieto.
pub fn dibujar_reflejo(lado: usize) -> Vec<u8> {
    let radio = lado as f64 / 2.0 - 1.0;
    let centro = lado as f64 / 2.0;
    let mut px = vec![255u8; lado * lado * 4];
    for y in 0..lado {
        for x in 0..lado {
            let (dx, dy) = (x as f64 + 0.5 - centro, y as f64 + 0.5 - centro);
            let r = (dx * dx + dy * dy).sqrt() / radio;
            let a = if (R_AGUJERO..=1.0).contains(&r) { reflejo(dy.atan2(dx)) * reflectancia(r, radio) } else { 0.0 };
            px[(y * lado + x) * 4 + 3] = (a * 255.0) as u8;
        }
    }
    px
}

/// Dibuja un disco de vinilo en un lienzo cuadrado RGBA de `lado` píxeles.
/// `luz`: 1 con el reflejo pintado (icono); casi 0 si se superpone `dibujar_reflejo`.
pub fn dibujar_disco(lado: usize, color: Rgb, luz: f64) -> Vec<u8> {
    const SS: usize = 3; // supermuestreo para suavizar bordes
    let radio = lado as f64 / 2.0 - 1.0;
    let centro = lado as f64 / 2.0;
    let mut px = vec![0u8; lado * lado * 4];
    for y in 0..lado {
        for x in 0..lado {
            let mut acc = [0.0f64; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let dx = x as f64 + (sx as f64 + 0.5) / SS as f64 - centro;
                    let dy = y as f64 + (sy as f64 + 0.5) / SS as f64 - centro;
                    let r = (dx * dx + dy * dy).sqrt() / radio;
                    let m = muestra_disco(r, dy.atan2(dx), radio, color, luz);
                    let a = m[3] / 255.0;
                    acc[0] += m[0] * a;
                    acc[1] += m[1] * a;
                    acc[2] += m[2] * a;
                    acc[3] += a;
                }
            }
            let i = (y * lado + x) * 4;
            if acc[3] > 0.0 {
                for k in 0..3 {
                    px[i + k] = (acc[k] / acc[3]).clamp(0.0, 255.0) as u8;
                }
                px[i + 3] = (acc[3] / (SS * SS) as f64 * 255.0).round() as u8;
            }
        }
    }
    px
}

/// Gira el tono de un color (en grados) y ajusta su saturación.
fn girar_tono(c: Rgb, grados: f64, saturacion: f64) -> [f64; 3] {
    let (r, g, b) = (c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let mut h = if delta < 1e-6 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let s = (if max > 0.0 { delta / max } else { 0.0 } * saturacion).min(1.0);
    h = (h + grados).rem_euclid(360.0);
    let f = |n: f64| {
        let k = (n + h / 60.0).rem_euclid(6.0);
        255.0 * (max - max * s * k.min(4.0 - k).clamp(0.0, 1.0))
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// Pinta un color con opacidad `a` (0..1) encima de un píxel RGBA.
fn pintar(base: &mut [f64; 4], rgb: [f64; 3], a: f64) {
    let ab = base[3] / 255.0;
    let total = a + ab * (1.0 - a);
    if total > 0.0 {
        for k in 0..3 {
            base[k] = (rgb[k] * a + base[k] * ab * (1.0 - a)) / total;
        }
    }
    base[3] = total * 255.0;
}

/// Fondo del vídeo, con el plato, la sombra bajo el disco y el panel de
/// cristal donde van los textos (`panel` = x, y, ancho, alto).
///
/// Sin carátula es opaco: manchas de luz suaves con el color de la etiqueta
/// y dos tonos vecinos. Con carátula es un velo semitransparente (viñeta,
/// sombras y panel) que se pone encima de la carátula desenfocada.
pub fn dibujar_fondo(
    ancho: usize,
    alto: usize,
    color: Rgb,
    disco: (f64, f64, f64),
    velo: bool,
    panel: (f64, f64, f64, f64),
    chasis: bool,
) -> Vec<u8> {
    let (cx, cy, radio) = disco;
    let (w, h) = (ancho as f64, alto as f64);
    let diag = (w * w + h * h).sqrt();
    let plato = radio * R_PLATO;
    // Manchas de luz: (x, y, radio, intensidad, color).
    // Con el tocadiscos el fondo es un gris de estudio con solo un toque de color.
    let k = if chasis { 0.38 } else { 1.0 };
    let manchas = [
        (cx, cy, diag * 0.55, 0.30 * k, girar_tono(color, 0.0, 1.0)),
        (w * 0.98, h * 1.02, diag * 0.55, 0.30 * k, girar_tono(color, 50.0, 0.9)),
        (w * 0.80, -h * 0.10, diag * 0.45, 0.22 * k, girar_tono(color, -70.0, 0.8)),
    ];
    let gris_base = if chasis { 27.0 } else { 10.0 };
    let radio_panel = panel.2.min(panel.3) * 0.07;
    let mut px = vec![0u8; ancho * alto * 4];
    for y in 0..alto {
        for x in 0..ancho {
            let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            // Viñeta respecto al centro del lienzo.
            let dc = ((fx - w / 2.0).powi(2) + (fy - h / 2.0).powi(2)).sqrt() / (diag / 2.0);
            let vineta = 1.0 - 0.50 * dc.powf(1.8);
            // Sombra suave y desplazada bajo el plato.
            let ds = ((fx - cx - radio * 0.04).powi(2) + (fy - cy - radio * 0.07).powi(2)).sqrt();
            let sombra = if chasis { 1.0 } else { 1.0 - 0.7 * (1.0 - ((ds - plato) / (radio * 0.16)).clamp(0.0, 1.0)).powi(2) };
            let luz = vineta * sombra;
            let ruido = (azar(x as f64 * 0.37 + y as f64 * 91.7) - 0.5) * 2.0;

            let mut rgba = if velo {
                [0.0, 0.0, 0.0, 255.0 * (1.0 - 0.60 * luz)]
            } else {
                let mut c = [gris_base, gris_base, gris_base + 4.0, 255.0];
                for (mx, my, mr, fuerza, tono) in &manchas {
                    let dm = ((fx - mx).powi(2) + (fy - my).powi(2)).sqrt();
                    let f = (1.0 - dm / mr).clamp(0.0, 1.0).powi(2) * fuerza;
                    for k in 0..3 {
                        c[k] += tono[k] * f;
                    }
                }
                for v in c.iter_mut().take(3) {
                    *v = *v * luz + ruido;
                }
                c
            };

            // Panel de cristal: relleno translúcido y un filo claro.
            let qx = (fx - panel.0 - panel.2 / 2.0).abs() - panel.2 / 2.0 + radio_panel;
            let qy = (fy - panel.1 - panel.3 / 2.0).abs() - panel.3 / 2.0 + radio_panel;
            let dp = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radio_panel;
            let dentro = (0.5 - dp).clamp(0.0, 1.0);
            if dentro > 0.0 {
                if velo {
                    pintar(&mut rgba, [0.0, 0.0, 0.0], 0.28 * dentro);
                }
                // Algo más claro arriba, como un cristal iluminado desde lo alto.
                let brillo = 0.075 - 0.035 * ((fy - panel.1) / panel.3).clamp(0.0, 1.0);
                pintar(&mut rgba, [255.0, 255.0, 255.0], brillo * dentro);
                let filo = (1.0 - (dp + 1.0).abs()).clamp(0.0, 1.0);
                pintar(&mut rgba, [255.0, 255.0, 255.0], 0.16 * filo);
            }

            if chasis {
                pintar_tocadiscos(&mut rgba, (fx, fy), disco);
            } else {
                // Plato: un aro metálico oscuro que asoma bajo el disco.
                let cobertura = (plato - d + 0.5).clamp(0.0, 1.0);
                if cobertura > 0.0 {
                    let aro = ((d / plato - 0.985) / 0.015).clamp(0.0, 1.0);
                    let v = 26.0 + 30.0 * aro * (0.6 + 0.4 * reflejo((fy - cy).atan2(fx - cx)) * 2.0);
                    for (k, c) in rgba.iter_mut().enumerate() {
                        let destino = if k == 3 { 255.0 } else { v };
                        *c = mezcla(*c, destino, cobertura);
                    }
                }
            }
            let i = (y * ancho + x) * 4;
            for k in 0..4 {
                px[i + k] = rgba[k].clamp(0.0, 255.0) as u8;
            }
        }
    }
    px
}

/// Distancia con signo a un rectángulo de esquinas redondeadas centrado en `c`.
fn rect_redondo(p: (f64, f64), c: (f64, f64), medio: (f64, f64), radio: f64) -> f64 {
    let qx = (p.0 - c.0).abs() - medio.0 + radio;
    let qy = (p.1 - c.1).abs() - medio.1 + radio;
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radio
}

/// Pinta en un píxel el chasis de un tocadiscos de aluminio visto desde
/// arriba: carcasa cepillada, plato con corona de puntos, botones, hueco
/// del adaptador y control de velocidad. Es un diseño propio y genérico.
fn pintar_tocadiscos(rgba: &mut [f64; 4], p: (f64, f64), disco: (f64, f64, f64)) {
    let (cx, cy, r) = disco;
    let en = |x: f64, y: f64| (cx + x * r, cy + y * r);
    let cob = |d: f64| (0.5 - d).clamp(0.0, 1.0);
    let gris = |g: f64| [g, g, g + 2.0];

    // Carcasa y su sombra sobre la mesa.
    let (centro, medio) = (en(0.105, -0.04), (1.275 * r, 1.18 * r));
    let d_carcasa = rect_redondo(p, centro, medio, 0.06 * r);
    let d_sombra = rect_redondo((p.0 - 0.03 * r, p.1 - 0.05 * r), centro, medio, 0.06 * r);
    pintar(rgba, [0.0; 3], 0.6 * (1.0 - (d_sombra / (0.14 * r)).clamp(0.0, 1.0)).powi(2));
    if d_carcasa > 0.5 {
        return;
    }
    // Aluminio cepillado: vetas horizontales finas y una luz que cae desde arriba a la izquierda.
    let veta = (azar(p.1.floor() * 7.13) - 0.5) * 11.0 + (azar(p.0 * 0.31 + p.1 * 57.3) - 0.5) * 5.0;
    let luz = 1.0 - ((p.0 - centro.0) / medio.0 + (p.1 - centro.1) / medio.1) * 0.5;
    let metal = |base: f64| gris(base + 16.0 * luz + veta);
    let mut canto = 0.0;
    if d_carcasa > -3.0 {
        // Bisel: claro arriba y a la izquierda, oscuro abajo y a la derecha.
        canto = if (p.0 - centro.0) / medio.0 + (p.1 - centro.1) / medio.1 < 0.0 { 34.0 } else { -46.0 };
    }
    pintar(rgba, metal(166.0 + canto), cob(d_carcasa));

    // Pieza hundida: contorno oscuro y relleno.
    fn hundida(rgba: &mut [f64; 4], d: f64, relleno: [f64; 3]) {
        pintar(rgba, [92.0, 92.0, 94.0], (0.5 - d).clamp(0.0, 1.0));
        pintar(rgba, relleno, (-1.5 - d).clamp(0.0, 1.0));
    }

    // Botón de arranque y dos de velocidad, con su piloto.
    hundida(rgba, rect_redondo(p, en(-0.96, 0.99), (0.115 * r, 0.075 * r), 0.016 * r), metal(182.0));
    hundida(rgba, rect_redondo(p, en(-0.705, 1.045), (0.055 * r, 0.03 * r), 0.01 * r), metal(178.0));
    hundida(rgba, rect_redondo(p, en(-0.565, 1.075), (0.055 * r, 0.03 * r), 0.01 * r), metal(178.0));
    let piloto = en(-0.74, 1.045);
    let d = ((p.0 - piloto.0).powi(2) + (p.1 - piloto.1).powi(2)).sqrt() - 0.009 * r;
    pintar(rgba, [235.0, 60.0, 50.0], cob(d));

    // Hueco con el adaptador para discos de 45.
    let hueco = en(-0.90, -0.97);
    let dh = ((p.0 - hueco.0).powi(2) + (p.1 - hueco.1).powi(2)).sqrt();
    hundida(rgba, dh - 0.105 * r, gris(196.0 + 14.0 * (dh * 0.55).cos() + veta * 0.4));
    pintar(rgba, gris(120.0), cob((dh - 0.062 * r).abs() - 1.0));
    pintar(rgba, gris(30.0), cob(dh - 0.022 * r));

    // Control de velocidad: placa, ranura, marcas y mando deslizante.
    hundida(rgba, rect_redondo(p, en(1.245, 0.61), (0.105 * r, 0.40 * r), 0.014 * r), metal(152.0));
    let ranura = en(1.275, 0.61);
    pintar(rgba, gris(26.0), cob(rect_redondo(p, ranura, (0.014 * r, 0.31 * r), 0.014 * r)));
    let paso = 0.062 * r;
    let fila = ((p.1 - ranura.1) / paso).round();
    if fila.abs() <= 5.0 {
        let largo = if fila == 0.0 { 0.034 } else { 0.022 } * r;
        let marca = (ranura.0 - 0.038 * r - largo / 2.0, ranura.1 + fila * paso);
        pintar(rgba, gris(64.0), cob(rect_redondo(p, marca, (largo / 2.0, 1.0), 0.0)));
    }
    let mando = (ranura.0, ranura.1 + 0.04 * r);
    let d_mando = rect_redondo(p, mando, (0.060 * r, 0.034 * r), 0.006 * r);
    pintar(rgba, [0.0; 3], 0.35 * (1.0 - ((d_mando - 1.0) / (0.02 * r)).clamp(0.0, 1.0)));
    pintar(rgba, gris(54.0 - 20.0 * (p.1 - mando.1) / (0.034 * r)), cob(d_mando));
    pintar(rgba, gris(215.0), cob((p.1 - mando.1).abs() - 1.0) * cob(d_mando + 3.0));

    // Plato: foso oscuro, corona torneada con tres filas de puntos y esterilla.
    let d = ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt();
    let ang = (p.1 - cy).atan2(p.0 - cx);
    pintar(rgba, gris(24.0), cob(d - 1.128 * r));
    let brillo = reflejo(ang);
    let borde = if d > 1.092 * r { 30.0 } else { 0.0 };
    pintar(rgba, gris(138.0 + 150.0 * brillo + borde), cob(d - 1.106 * r));
    for (fila, n) in [(1.028, 168.0), (1.050, 172.0), (1.072, 176.0)] {
        let celda = ang * n / std::f64::consts::TAU;
        let arco = (celda - celda.round()) * std::f64::consts::TAU * d / n;
        let dp = (arco.powi(2) + (d - fila * r).powi(2)).sqrt() - 0.0062 * r;
        pintar(rgba, gris(58.0 + 60.0 * brillo), cob(dp));
    }
    pintar(rgba, gris(70.0), cob((d - 1.006 * r).abs() - 1.5));
    pintar(rgba, gris(20.0), cob(d - 1.002 * r));
}

/// Círculo relleno, para el tirador de la barra de progreso.
pub fn dibujar_punto(lado: usize, color: [u8; 3]) -> Vec<u8> {
    let c = lado as f64 / 2.0;
    let mut px = vec![0u8; lado * lado * 4];
    for y in 0..lado {
        for x in 0..lado {
            let d = ((x as f64 + 0.5 - c).powi(2) + (y as f64 + 0.5 - c).powi(2)).sqrt();
            let i = (y * lado + x) * 4;
            px[i..i + 3].copy_from_slice(&color);
            px[i + 3] = ((c - d).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    px
}

type P = (f64, f64);

fn suma(a: P, dir: P, t: f64) -> P {
    (a.0 + dir.0 * t, a.1 + dir.1 * t)
}

fn unitario(a: P, b: P) -> P {
    let (x, y) = (b.0 - a.0, b.1 - a.1);
    let n = (x * x + y * y).sqrt();
    (x / n, y / n)
}

fn girar(v: P, grados: f64) -> P {
    let (s, c) = grados.to_radians().sin_cos();
    (v.0 * c - v.1 * s, v.0 * s + v.1 * c)
}

/// Coordenadas de `p` en el eje que sale de `o` con dirección `dir`:
/// (a lo largo, a lo ancho).
fn local(p: P, o: P, dir: P) -> P {
    let (qx, qy) = (p.0 - o.0, p.1 - o.1);
    (qx * dir.0 + qy * dir.1, -qx * dir.1 + qy * dir.0)
}

fn circulo(p: P, c: P, r: f64) -> f64 {
    ((p.0 - c.0).powi(2) + (p.1 - c.1).powi(2)).sqrt() - r
}

/// Cápsula (segmento con extremos redondos) de `a` a `b`.
fn capsula(p: P, a: P, b: P, hw: f64) -> f64 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    ((p.0 - a.0 - t * vx).powi(2) + (p.1 - a.1 - t * vy).powi(2)).sqrt() - hw
}

/// Sombreado de un cilindro visto desde arriba: `v` va de -1 a 1 a lo ancho.
fn cilindro(v: f64, oscuro: f64, claro: f64) -> [f64; 3] {
    let g = oscuro + (claro - oscuro) * (-((v + 0.3) / 0.38).powi(2)).exp() - 0.25 * oscuro * v * v;
    [g, g, g + 3.0]
}

/// Posición del eje del brazo.
fn eje_brazo(disco: (f64, f64, f64)) -> P {
    (disco.0 + 1.13 * disco.2, disco.1 - 0.80 * disco.2)
}

/// Giro del brazo (radianes, en sentido horario) respecto a como se dibuja,
/// con la aguja al principio y al final de los surcos.
pub fn recorrido_brazo() -> (f64, f64) {
    let (eje, largo) = (1.13f64.hypot(0.80), 0.53f64.hypot(1.16));
    // Ángulo en el eje entre el centro del disco y una aguja a distancia `r` del centro.
    let angulo = |r: f64| ((eje * eje + largo * largo - r * r) / (2.0 * eje * largo)).acos();
    let dibujado = angulo(0.60f64.hypot(0.36));
    (dibujado - angulo(0.94), dibujado - angulo(R_ETIQUETA + 0.07))
}

/// Brazo del tocadiscos en un cuadro RGBA centrado en su eje, para poder
/// girarlo. Con `movil` dibuja lo que se mueve (contrapeso, tubo,
/// portacápsulas y cápsula); sin él, la placa, el mando y el apoyo.
/// Devuelve (x, y, lado, píxeles); x e y pueden ser negativos.
pub fn dibujar_brazo(disco: (f64, f64, f64), color: Rgb, movil: bool) -> (i32, i32, usize, Vec<u8>) {
    let (cx, cy, r) = disco;
    let pivote = eje_brazo(disco);
    let aguja = (cx + 0.60 * r, cy + 0.36 * r);
    // El portacápsulas va acodado hacia el centro del disco, como en un brazo real.
    let cabezal = girar(unitario(pivote, aguja), 18.0);
    let codo = suma(aguja, cabezal, -0.17 * r);
    let frente = suma(aguja, cabezal, 0.045 * r);
    let tubo = unitario(pivote, codo);
    let largo_cabezal = 0.215 * r;
    let asa_a = suma(codo, cabezal, 0.15 * r);
    let asa_b = suma(asa_a, girar(cabezal, -70.0), 0.13 * r);
    let reposo = suma(pivote, girar(tubo, -24.0), 0.45 * r);
    let mando = (pivote.0 + 0.085 * r, pivote.1 + 0.105 * r);
    let acento = [color.0 as f64, color.1 as f64, color.2 as f64];

    // Devuelve la distancia a la pieza más cercana y el color de la que queda encima.
    let escena = |p: P| -> (f64, Option<[f64; 3]>) {
        let mut cerca = f64::MAX;
        let mut arriba = None;
        let mut pieza = |d: f64, c: [f64; 3]| {
            cerca = cerca.min(d);
            if d < 0.0 {
                arriba = Some(c);
            }
        };
        let gris = |g: f64| [g, g, g + 3.0];

        if !movil {
            // Placa base.
            let d = circulo(p, pivote, 0.165 * r);
            let borde = ((d / (0.165 * r) + 0.10) / 0.10).clamp(0.0, 1.0);
            pieza(d, gris(24.0 + 26.0 * borde));
            // Mando del antideslizamiento y apoyo del brazo.
            let d = circulo(p, mando, 0.036 * r);
            pieza(d, gris(150.0 + 70.0 * d / (0.036 * r)));
            let d = circulo(p, reposo, 0.040 * r);
            pieza(d, gris(34.0 + 50.0 * ((d / (0.040 * r) + 0.25) / 0.25).clamp(0.0, 1.0)));
            pieza(circulo(p, reposo, 0.016 * r), gris(12.0));
            return (cerca, arriba);
        }

        // Parte trasera del tubo, contrapeso y su anillo graduado.
        let (u, v) = local(p, pivote, (-tubo.0, -tubo.1));
        pieza(capsula(p, pivote, suma(pivote, tubo, -0.16 * r), 0.017 * r), cilindro(v / (0.017 * r), 95.0, 235.0));
        let d = ((u - 0.25 * r).abs() - 0.11 * r).max(v.abs() - 0.064 * r);
        let estria = 0.86 + 0.14 * (u * 0.9).sin();
        let c = cilindro(v / (0.064 * r), 22.0, 105.0);
        pieza(d, [c[0] * estria, c[1] * estria, c[2] * estria]);
        let d = ((u - 0.14 * r).abs() - 0.016 * r).max(v.abs() - 0.068 * r);
        pieza(d, cilindro(v / (0.068 * r), 95.0, 240.0));

        // Carcasa del eje.
        let d = circulo(p, pivote, 0.082 * r);
        let k = -d / (0.082 * r);
        pieza(d, gris(if k < 0.16 { 165.0 } else { 62.0 + 46.0 * (pivote.1 - p.1) / (0.082 * r) }));

        // Cápsula (asoma por delante del portacápsulas) y asa.
        let (u, v) = local(p, codo, cabezal);
        let d = ((u - 0.165 * r).abs() - 0.085 * r).max(v.abs() - 0.034 * r);
        let luz = 0.72 + 0.28 * (-((v / (0.034 * r) + 0.3) / 0.5).powi(2)).exp();
        pieza(d, [acento[0] * luz, acento[1] * luz, acento[2] * luz]);
        pieza(capsula(p, asa_a, asa_b, 0.008 * r), gris(205.0));
        pieza(circulo(p, asa_b, 0.013 * r), gris(225.0));

        // Tubo y casquillo de unión.
        let (ut, vt) = local(p, pivote, tubo);
        pieza(capsula(p, pivote, codo, 0.0125 * r), cilindro(vt / (0.0125 * r), 105.0, 245.0));
        let largo_tubo = local(codo, pivote, tubo).0;
        let d = ((ut - largo_tubo + 0.012 * r).abs() - 0.024 * r).max(vt.abs() - 0.020 * r);
        pieza(d, cilindro(vt / (0.020 * r), 30.0, 110.0));

        // Portacápsulas: se ensancha hacia delante; lleva dos ranuras con sus tornillos.
        let hw = mezcla(0.020, 0.041, (u / largo_cabezal).clamp(0.0, 1.0)) * r;
        let d = ((u - largo_cabezal / 2.0).abs() - largo_cabezal / 2.0).max(v.abs() - hw);
        pieza(d, cilindro(v / hw, 110.0, 222.0));
        for lado in [-1.0, 1.0] {
            let ranura = |t: f64| suma(suma(codo, cabezal, t * largo_cabezal), girar(cabezal, 90.0), lado * 0.021 * r);
            pieza(capsula(p, ranura(0.52), ranura(0.86), 0.0055 * r), gris(40.0));
            let d = circulo(p, ranura(0.70), 0.0105 * r);
            pieza(d, gris(70.0 - 40.0 * d / (0.0105 * r)));
        }
        pieza(circulo(p, frente, 0.0), gris(0.0)); // solo para incluir la punta en la sombra

        // Tapa del eje.
        let d = circulo(p, pivote, 0.043 * r);
        let giro = ((p.1 - pivote.1).atan2(p.0 - pivote.0) * 2.0 + 1.0).cos();
        pieza(d, gris(175.0 + 45.0 * giro + 30.0 * d / (0.043 * r)));
        pieza(circulo(p, pivote, 0.013 * r), gris(28.0));

        (cerca, arriba)
    };

    let lado = (1.42 * r).ceil() as usize * 2;
    let (x0, y0) = (pivote.0.round() as i32 - lado as i32 / 2, pivote.1.round() as i32 - lado as i32 / 2);
    let (w, h) = (lado, lado);

    const SS: usize = 3;
    let caida = (0.030 * r, 0.050 * r);
    let mut px = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x0 as f64 + x as f64, y0 as f64 + y as f64);
            let p = (fx + 0.5, fy + 0.5);
            // Sombra difusa de todo el conjunto.
            let (d_sombra, _) = escena((p.0 - caida.0, p.1 - caida.1));
            let a_sombra = 0.50 * (1.0 - (d_sombra / (0.05 * r) + 0.35).clamp(0.0, 1.0)).powi(2);
            // Piezas, con supermuestreo solo cerca de alguna.
            let (mut cob, mut col) = (0.0, [0.0; 3]);
            if escena(p).0 < 1.5 {
                for sy in 0..SS {
                    for sx in 0..SS {
                        let q = (
                            fx + (sx as f64 + 0.5) / SS as f64,
                            fy + (sy as f64 + 0.5) / SS as f64,
                        );
                        if let (_, Some(c)) = escena(q) {
                            cob += 1.0;
                            for k in 0..3 {
                                col[k] += c[k];
                            }
                        }
                    }
                }
            }
            let a = cob / (SS * SS) as f64;
            let total = a + a_sombra * (1.0 - a);
            let i = (y * w + x) * 4;
            if total > 0.0 {
                for k in 0..3 {
                    px[i + k] = (col[k] / cob.max(1.0) * a / total).clamp(0.0, 255.0) as u8;
                }
                px[i + 3] = (total * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    (x0, y0, lado, px)
}

/// Pinta una capa cuadrada RGBA sobre un lienzo RGBA de `ancho` píxeles.
pub fn superponer(lienzo: &mut [u8], ancho: usize, (x0, y0, lado, capa): &(i32, i32, usize, Vec<u8>)) {
    let alto = lienzo.len() / 4 / ancho;
    for (i, c) in capa.chunks(4).enumerate().filter(|(_, c)| c[3] > 0) {
        let (x, y) = (x0 + (i % lado) as i32, y0 + (i / lado) as i32);
        if (0..ancho as i32).contains(&x) && (0..alto as i32).contains(&y) {
            let p = (y as usize * ancho + x as usize) * 4;
            let mut base = [0, 1, 2, 3].map(|k| lienzo[p + k] as f64);
            pintar(&mut base, [c[0] as f64, c[1] as f64, c[2] as f64], c[3] as f64 / 255.0);
            for k in 0..4 {
                lienzo[p + k] = base[k].clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Piezas del diseño «ondas»: anillos de onda de colores alrededor del disco.
pub struct Ondas {
    /// Mapas para remap: de cada píxel del vídeo a la tira de ondas.
    pub mapa_x: Vec<u16>,
    pub mapa_y: Vec<u16>,
    /// Color de cada píxel (RGBA opaco), según su anillo y su ángulo.
    pub colores: Vec<u8>,
}

/// Prepara los anillos de onda. La tira de origen mide `tira_ancho` de ancho
/// y tiene `bandas` franjas de `banda_alto` píxeles (graves, medios y agudos),
/// una encima de otra. Cada anillo enrolla una franja alrededor del disco,
/// reflejada a izquierda y derecha para que cierre sin costura.
pub fn preparar_ondas(
    lienzo: (usize, usize),
    disco: (f64, f64, f64),
    color: Rgb,
    tira_ancho: usize,
    banda_alto: usize,
    bandas: usize,
) -> Ondas {
    let (ancho, alto) = lienzo;
    let (cx, cy, r) = disco;
    let inicio = r * 1.02;
    let n = ancho * alto;
    let mut o = Ondas { mapa_x: vec![0; n], mapa_y: vec![0; n], colores: vec![255; n * 4] };
    for y in 0..alto {
        for x in 0..ancho {
            let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
            let d = (dx * dx + dy * dy).sqrt() - inicio;
            let i = y * ancho + x;
            if d < 0.0 {
                o.colores[i * 4..i * 4 + 3].fill(0);
                continue;
            }
            let u = dx.atan2(-dy).abs() / PI; // 0 arriba, 1 abajo
            let anillo = (d / banda_alto as f64).floor();
            let k = anillo as usize;
            let en_banda = (d - anillo * banda_alto as f64).min(banda_alto as f64 - 1.0);
            // Los anillos alternos van al revés para que no se repita el dibujo.
            let ux = if k % 2 == 0 { u } else { 1.0 - u };
            o.mapa_x[i] = (ux * (tira_ancho - 1) as f64).round() as u16;
            o.mapa_y[i] = ((k % bandas * banda_alto) as f64 + en_banda).round() as u16;
            // Cada anillo cambia de tono, y el tono gira un poco a lo largo del anillo.
            let tono = girar_tono(color, anillo * 48.0 + u * 70.0, 1.0);
            let luz = (1.0 - 0.085 * anillo).max(0.30);
            let max = tono[0].max(tono[1]).max(tono[2]).max(1.0);
            for c in 0..3 {
                o.colores[i * 4 + c] = (tono[c] / max * 255.0 * luz) as u8;
            }
        }
    }
    o
}

/// Velo que va sobre las ondas: sombra alrededor del disco, viñeta y un
/// oscurecido en la zona de los textos (de `texto_y` hacia abajo).
pub fn dibujar_velo_ondas(ancho: usize, alto: usize, disco: (f64, f64, f64), texto_y: f64) -> Vec<u8> {
    let (cx, cy, r) = disco;
    let diag = ((ancho * ancho + alto * alto) as f64).sqrt();
    let mut px = vec![0u8; ancho * alto * 4];
    for y in 0..alto {
        for x in 0..ancho {
            let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
            let d = ((fx - cx).powi(2) + (fy - cy - r * 0.03).powi(2)).sqrt();
            let sombra = 0.75 * (1.0 - ((d - r) / (r * 0.22)).clamp(0.0, 1.0)).powi(2);
            let dc = ((fx - ancho as f64 / 2.0).powi(2) + (fy - alto as f64 / 2.0).powi(2)).sqrt() / (diag / 2.0);
            let vineta = 0.45 * dc.powf(2.2);
            let texto = 0.80 * ((fy - texto_y + 110.0) / 110.0).clamp(0.0, 1.0);
            let a = 1.0 - (1.0 - sombra) * (1.0 - vineta) * (1.0 - texto);
            px[(y * ancho + x) * 4 + 3] = (a * 255.0) as u8;
        }
    }
    px
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn la_aguja_recorre_los_surcos_hacia_dentro() {
        let (inicio, fin) = recorrido_brazo();
        for (giro, radio) in [(inicio, 0.94), (fin, R_ETIQUETA + 0.07)] {
            // Aguja respecto al eje, girada en sentido horario (y hacia abajo).
            let a = girar((-0.53, 1.16), giro.to_degrees());
            assert!(((1.13 + a.0).hypot(-0.80 + a.1) - radio).abs() < 1e-6);
        }
    }
}
