//! Espectro de la canción para el visualizador de barras.

use std::f64::consts::{PI, TAU};

/// Frecuencia a la que hay que decodificar el audio: 735 muestras por fotograma a 30 fps.
pub const FRECUENCIA: usize = 22050;
const SALTO: usize = FRECUENCIA / 30;
const N: usize = 2048;

/// FFT compleja in situ, radix 2.
fn fft(a: &mut [(f64, f64)]) {
    let n = a.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            a.swap(i, j);
        }
    }
    let mut largo = 2;
    while largo <= n {
        for bloque in a.chunks_mut(largo) {
            let (izq, der) = bloque.split_at_mut(largo / 2);
            for (k, (x, y)) in izq.iter_mut().zip(der).enumerate() {
                let (s, c) = (-TAU * k as f64 / largo as f64).sin_cos();
                let t = (y.0 * c - y.1 * s, y.0 * s + y.1 * c);
                *y = (x.0 - t.0, x.1 - t.1);
                *x = (x.0 + t.0, x.1 + t.1);
            }
        }
        largo *= 2;
    }
}

/// Altura (0..1) de cada barra en cada fotograma, de graves a agudos, relativa
/// a los momentos más fuertes de la propia canción.
pub fn niveles(pcm: &[f32], barras: usize) -> Vec<Vec<f64>> {
    let (f_min, f_max) = (45.0f64, 9500.0f64);
    let limite = |i: usize| f_min * (f_max / f_min).powf(i as f64 / barras as f64) * N as f64 / FRECUENCIA as f64;
    let mut cuadros: Vec<Vec<f64>> = Vec::new();
    let mut buf = vec![(0.0, 0.0); N];
    for centro in (0..pcm.len()).step_by(SALTO) {
        for (k, b) in buf.iter_mut().enumerate() {
            let muestra = (centro + k).checked_sub(N / 2).and_then(|i| pcm.get(i)).copied().unwrap_or(0.0);
            *b = (muestra as f64 * (0.5 - 0.5 * (TAU * k as f64 / N as f64).cos()), 0.0);
        }
        fft(&mut buf);
        let modulo = |k: usize| buf[k].0.hypot(buf[k].1);
        cuadros.push(
            (0..barras)
                .map(|i| {
                    let (a, b) = (limite(i), limite(i + 1));
                    // En los graves una barra ocupa menos de una banda de la FFT: se interpola.
                    let medio = (a + b) / 2.0;
                    let k = medio as usize;
                    let interpolado = modulo(k) + (modulo(k + 1) - modulo(k)) * medio.fract();
                    let maximo = (a.ceil() as usize..=b as usize).map(modulo).fold(interpolado, f64::max);
                    // La música pierde energía hacia los agudos: +3 dB por octava lo compensa.
                    20.0 * maximo.max(1e-9).log10() + 3.0 * medio.log2()
                })
                .collect(),
        );
    }
    let mut todos: Vec<f64> = cuadros.iter().flatten().copied().collect();
    todos.sort_by(f64::total_cmp);
    let Some(&fuerte) = todos.get(todos.len() * 995 / 1000) else { return cuadros };
    // Suben al instante y caen poco a poco.
    let mut previo = vec![0.0f64; barras];
    for cuadro in &mut cuadros {
        for (v, p) in cuadro.iter_mut().zip(&mut previo) {
            *p = ((*v - fuerte) / 42.0 + 1.0).clamp(0.0, 1.0).max(*p * 0.86 - 0.005);
            *v = *p;
        }
    }
    cuadros
}

/// Fotogramas en gris con dos columnas por barra (barra y hueco) y `alto` filas,
/// para ampliar sin suavizar. Las barras crecen desde el centro.
pub fn dibujar(niveles: &[Vec<f64>], alto: usize) -> Vec<u8> {
    let mut px = Vec::new();
    for cuadro in niveles {
        for y in 0..alto {
            let d = (y as f64 + 0.5 - alto as f64 / 2.0).abs();
            for v in cuadro {
                // Perfil redondeado hacia los extremos y un punto mínimo en los silencios.
                let medio = (v * (PI / 2.0 * v).sin() * alto as f64 / 2.0).max(2.0);
                px.extend([((medio - d + 0.5).clamp(0.0, 1.0) * 235.0) as u8, 0]);
            }
        }
    }
    px
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn un_tono_enciende_su_barra() {
        let tono: Vec<f32> =
            (0..FRECUENCIA).map(|i| (TAU * 1000.0 * i as f64 / FRECUENCIA as f64).sin() as f32).collect();
        let n = niveles(&tono, 40);
        assert_eq!(n.len(), 30);
        let mayor = (0..40).max_by(|a, b| n[15][*a].total_cmp(&n[15][*b])).unwrap();
        let esperada = ((1000.0f64 / 45.0).ln() / (9500.0f64 / 45.0).ln() * 40.0) as usize;
        assert!(mayor.abs_diff(esperada) <= 1, "barra {mayor}, esperada {esperada}");
        assert!(n[15][2] < 0.2, "los graves deberían estar apagados");
    }

    #[test]
    fn silencio_y_vacio_no_fallan() {
        assert!(niveles(&[], 10).is_empty());
        assert_eq!(dibujar(&niveles(&[0.0; 1470], 10), 20).len(), 2 * 10 * 2 * 20);
    }
}
