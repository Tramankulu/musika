//! musika — prepara una canción para las plataformas de streaming y,
//! opcionalmente, genera un vídeo de un disco girando con el nombre de la canción.
//!
//! No tiene dependencias de Rust: todo el trabajo de audio y vídeo lo hace
//! FFmpeg, que debe estar instalado (o junto al ejecutable).

mod espectro;
mod imagen;

use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

type Res<T> = Result<T, String>;

// ───────────────────────── Plataformas ─────────────────────────

struct Plataforma {
    id: &'static str,
    nombre: &'static str,
    lufs: f64,
    pico: f64,
}

/// Niveles de referencia habituales de cada plataforma (sonoridad integrada
/// en LUFS y pico real máximo en dBTP).
const PLATAFORMAS: &[Plataforma] = &[
    Plataforma { id: "spotify", nombre: "Spotify", lufs: -14.0, pico: -1.0 },
    Plataforma { id: "youtube", nombre: "YouTube", lufs: -14.0, pico: -1.0 },
    Plataforma { id: "apple", nombre: "Apple Music", lufs: -16.0, pico: -1.0 },
    Plataforma { id: "tidal", nombre: "Tidal", lufs: -14.0, pico: -1.0 },
    Plataforma { id: "amazon", nombre: "Amazon Music", lufs: -14.0, pico: -2.0 },
    Plataforma { id: "deezer", nombre: "Deezer", lufs: -15.0, pico: -1.0 },
    Plataforma { id: "soundcloud", nombre: "SoundCloud", lufs: -14.0, pico: -1.0 },
];

#[derive(Clone)]
struct Objetivo {
    id: String,
    nombre: String,
    lufs: f64,
    pico: f64,
}

// ───────────────────────── Opciones ─────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Salida {
    Audio,
    Video,
    Ambos,
}

struct Opciones {
    entrada: PathBuf,
    plataformas: Vec<String>,
    salida: Salida,
    titulo: Option<String>,
    artista: Option<String>,
    formato: String,
    dir: Option<PathBuf>,
    caratula: Option<PathBuf>,
    color: imagen::Rgb,
    lufs: Option<f64>,
    pico: Option<f64>,
    fuente: Option<PathBuf>,
    forzar: bool,
    rpm: f64,
    fondo: String,
    diseno: String,
    sin_ajuste: bool,
}

const AYUDA: &str = "\
musika — prepara una canción para Spotify, YouTube… y crea un vídeo de un disco girando

USO:
    musika <canción> [opciones]
    musika                      (sin argumentos: modo guiado con preguntas)

OPCIONES:
    -p, --plataforma <lista>    spotify, youtube, apple, tidal, amazon, deezer,
                                soundcloud o todas; varias separadas por comas
                                [por defecto: spotify]
    -s, --salida <tipo>         audio | video | ambos            [por defecto: audio]
    -t, --titulo <texto>        Nombre de la canción (por defecto: etiqueta o nombre del archivo)
    -a, --artista <texto>       Artista
    -f, --formato <fmt>         wav | flac | mp3 | m4a           [por defecto: wav]
    -o, --dir <carpeta>         Carpeta de salida (por defecto: la de la canción)
        --caratula <imagen>     Imagen para la etiqueta del disco y el fondo del vídeo
        --color <RRGGBB>        Color de la etiqueta y del fondo  [por defecto: D9482B]
        --lufs <n>              Sonoridad a medida, p. ej. -14 (crea la salida «personalizado»)
        --pico <n>              Pico real máximo a medida en dBTP, p. ej. -1
        --sin-ajuste            No toca el volumen: deja el audio como está en el original
        --forzar-nivel          Llega siempre al nivel pedido limitando los picos
                                (por defecto solo se aplica una ganancia fija)
        --diseno <tipo>         Diseño del vídeo:                        [por defecto: tocadiscos]
                                  tocadiscos  tocadiscos de aluminio con panel de reproductor
                                  ondas       solo el disco, con ondas de colores que
                                              siguen la música por detrás
        --fondo <tipo>          En el diseño tocadiscos: tocadiscos (con chasis) | liso
        --rpm <n>               Vueltas por minuto del disco en el vídeo    [por defecto: 8]
        --fuente <archivo.ttf>  Tipografía para los textos del vídeo
    -l, --listar                Muestra los niveles de cada plataforma
    -h, --ayuda                 Muestra esta ayuda

EJEMPLOS:
    musika cancion.wav
    musika cancion.mp3 -p spotify,apple -f flac
    musika cancion.wav -s video -t \"Mi canción\" -a \"Mi grupo\"
    musika cancion.wav -p todas -s ambos --caratula portada.jpg
";

fn parsear_color(s: &str) -> Res<imagen::Rgb> {
    let h = s.trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("Color no válido «{s}»: usa el formato RRGGBB, p. ej. D9482B"));
    }
    let n = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap();
    Ok((n(0), n(2), n(4)))
}

fn listar_plataformas() {
    println!("{:<12} {:<14} {:>8} {:>10}", "id", "plataforma", "LUFS", "pico dBTP");
    for p in PLATAFORMAS {
        println!("{:<12} {:<14} {:>8} {:>10}", p.id, p.nombre, p.lufs, p.pico);
    }
}

fn opciones_por_defecto(entrada: PathBuf) -> Opciones {
    Opciones {
        entrada,
        plataformas: vec!["spotify".into()],
        salida: Salida::Audio,
        titulo: None,
        artista: None,
        formato: "wav".into(),
        dir: None,
        caratula: None,
        color: (0xD9, 0x48, 0x2B),
        lufs: None,
        pico: None,
        fuente: None,
        forzar: false,
        rpm: 8.0,
        fondo: "tocadiscos".into(),
        diseno: "tocadiscos".into(),
        sin_ajuste: false,
    }
}

fn parsear_salida(s: &str) -> Res<Salida> {
    match s.to_lowercase().as_str() {
        "audio" | "1" => Ok(Salida::Audio),
        "video" | "vídeo" | "2" => Ok(Salida::Video),
        "ambos" | "3" => Ok(Salida::Ambos),
        _ => Err(format!("Salida no válida «{s}»: usa audio, video o ambos")),
    }
}

fn parsear_args(args: &[String]) -> Res<Option<Opciones>> {
    let mut o = opciones_por_defecto(PathBuf::new());
    let mut entrada: Option<PathBuf> = None;
    let mut plataformas_dadas = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut valor = || -> Res<String> {
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("Falta el valor de la opción {a}"))
        };
        match a {
            "-h" | "--ayuda" | "--help" => {
                print!("{AYUDA}");
                return Ok(None);
            }
            // Oculta: escribe el icono de la aplicación (lo usa el empaquetado).
            "--icono" => {
                let archivo = PathBuf::from(valor()?);
                imagen::escribir_png(&archivo, 256, 256, &imagen::dibujar_disco(256, (0xD9, 0x48, 0x2B), 1.0))
                    .map_err(|e| format!("No se pudo escribir {}: {e}", archivo.display()))?;
                return Ok(None);
            }
            // Oculta: la usa la ventana. Avisa del avance con líneas «PROGRESO» y
            // cancela el trabajo cuando se cierra la entrada estándar.
            "--ventana" => {
                VENTANA.store(true, Relaxed);
                std::thread::spawn(|| {
                    let _ = io::stdin().read_to_end(&mut Vec::new());
                    CANCELADO.store(true, Relaxed);
                });
            }
            "-l" | "--listar" => {
                listar_plataformas();
                return Ok(None);
            }
            "-p" | "--plataforma" => {
                o.plataformas = valor()?.split(',').map(|s| s.trim().to_lowercase()).collect();
                plataformas_dadas = true;
            }
            "-s" | "--salida" => o.salida = parsear_salida(&valor()?)?,
            "-t" | "--titulo" => o.titulo = Some(valor()?),
            "-a" | "--artista" => o.artista = Some(valor()?),
            "-f" | "--formato" => o.formato = valor()?.to_lowercase(),
            "-o" | "--dir" => o.dir = Some(PathBuf::from(valor()?)),
            "--caratula" => o.caratula = Some(PathBuf::from(valor()?)),
            "--color" => o.color = parsear_color(&valor()?)?,
            "--lufs" => o.lufs = Some(numero(&valor()?, "--lufs")?),
            "--pico" => o.pico = Some(numero(&valor()?, "--pico")?),
            "--fuente" => o.fuente = Some(PathBuf::from(valor()?)),
            "--forzar-nivel" => o.forzar = true,
            "--sin-ajuste" => o.sin_ajuste = true,
            "--rpm" => o.rpm = numero(&valor()?, "--rpm")?,
            "--fondo" => o.fondo = valor()?.to_lowercase(),
            "--diseno" | "--diseño" => o.diseno = valor()?.to_lowercase(),
            _ if a.starts_with('-') && a.len() > 1 => {
                return Err(format!("Opción desconocida: {a}\nUsa --ayuda para ver las opciones."))
            }
            _ => {
                if entrada.is_some() {
                    return Err("Solo se admite una canción cada vez.".into());
                }
                entrada = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    o.entrada = entrada.ok_or("Falta el archivo de la canción. Usa --ayuda para ver el uso.")?;
    if o.lufs.is_some() && !plataformas_dadas {
        o.plataformas.clear(); // solo la salida personalizada
    }
    Ok(Some(o))
}

fn numero(s: &str, opcion: &str) -> Res<f64> {
    s.replace(',', ".").parse().map_err(|_| format!("Valor numérico no válido para {opcion}: «{s}»"))
}

// ───────────────────────── Modo guiado ─────────────────────────

fn preguntar(texto: &str) -> String {
    print!("{texto}");
    let _ = io::stdout().flush();
    let mut s = String::new();
    let _ = io::stdin().read_line(&mut s);
    s.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}

fn modo_guiado() -> Res<Opciones> {
    println!("musika — modo guiado (usa «musika --ayuda» para ver las opciones de línea de comandos)\n");
    let ruta = preguntar("Arrastra aquí la canción o escribe su ruta: ");
    if ruta.is_empty() {
        return Err("No se ha indicado ninguna canción.".into());
    }
    let mut o = opciones_por_defecto(PathBuf::from(ruta));

    println!("\nPlataformas: spotify, youtube, apple, tidal, amazon, deezer, soundcloud, todas");
    let p = preguntar("¿Para qué plataformas? (separadas por comas) [spotify]: ");
    if !p.is_empty() {
        o.plataformas = p.split(',').map(|s| s.trim().to_lowercase()).collect();
    }
    let s = preguntar("\n¿Qué quieres obtener? 1) audio  2) vídeo del disco  3) ambos [1]: ");
    if !s.is_empty() {
        o.salida = parsear_salida(&s)?;
    }
    if o.salida != Salida::Video {
        let f = preguntar("Formato del audio: wav, flac, mp3, m4a [wav]: ");
        if !f.is_empty() {
            o.formato = f.to_lowercase();
        }
    }
    if o.salida != Salida::Audio {
        let t = preguntar("Nombre de la canción [Intro = el del archivo]: ");
        if !t.is_empty() {
            o.titulo = Some(t);
        }
        let a = preguntar("Artista [Intro = el del archivo]: ");
        if !a.is_empty() {
            o.artista = Some(a);
        }
        let ds = preguntar("Diseño del vídeo: 1) tocadiscos  2) disco con ondas de colores [1]: ");
        match ds.as_str() {
            "" | "1" | "tocadiscos" => {}
            "2" | "ondas" => o.diseno = "ondas".into(),
            _ => return Err(format!("Diseño no válido «{ds}»: usa 1 o 2")),
        }
        let c = preguntar("Imagen para la etiqueta del disco [Intro = ninguna]: ");
        if !c.is_empty() {
            o.caratula = Some(PathBuf::from(c));
        }
    }
    println!();
    Ok(o)
}

// ───────────────────────── FFmpeg ─────────────────────────

struct Ff {
    ffmpeg: PathBuf,
    ffprobe: Option<PathBuf>,
}

fn buscar_programa(nombre: &str) -> Option<PathBuf> {
    let exe = format!("{nombre}{}", std::env::consts::EXE_SUFFIX);
    let mut candidatos = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        candidatos.push(dir.join(&exe));
    }
    candidatos.push(PathBuf::from(&exe));
    candidatos.into_iter().find(|c| {
        Command::new(c)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

fn localizar_ffmpeg() -> Res<Ff> {
    let ffmpeg = buscar_programa("ffmpeg").ok_or(
        "No se encuentra FFmpeg. Instálalo y vuelve a intentarlo:\n  \
         Windows:  winget install ffmpeg   (o copia ffmpeg.exe junto a musika.exe)\n  \
         Ubuntu:   sudo apt install ffmpeg",
    )?;
    Ok(Ff { ffmpeg, ffprobe: buscar_programa("ffprobe") })
}

static VENTANA: AtomicBool = AtomicBool::new(false);
static CANCELADO: AtomicBool = AtomicBool::new(false);

/// Enseña el avance: a la ventana, en una línea aparte; en un terminal, sobre la misma línea.
fn mostrar_avance(hecho: f64, inicio: Instant) {
    let hecho = hecho.clamp(0.001, 1.0);
    let faltan = mm_ss(inicio.elapsed().as_secs_f64() * (1.0 - hecho) / hecho);
    let pct = (hecho * 100.0) as u32;
    if VENTANA.load(Relaxed) {
        // Si la ventana se ha cerrado, `println!` abortaría sin limpiar: se cancela.
        if writeln!(io::stdout(), "PROGRESO {pct} {faltan}").is_err() {
            CANCELADO.store(true, Relaxed);
        }
    } else if io::stdout().is_terminal() {
        print!("\r  {pct:3} %  ·  faltan {faltan}   ");
        let _ = io::stdout().flush();
    }
}

/// Ejecuta FFmpeg y devuelve lo que escribe por stderr. Con `duracion` va
/// mostrando el avance.
fn ffmpeg(ff: &Ff, dir: &Path, args: &[String], duracion: Option<f64>) -> Res<String> {
    let mut hijo = Command::new(&ff.ffmpeg)
        .current_dir(dir)
        .args(["-hide_banner", "-nostdin", "-nostats", "-y", "-progress", "pipe:1"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo ejecutar FFmpeg: {e}"))?;
    let mut stderr = hijo.stderr.take().expect("stderr es una tubería");
    let errores = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stderr.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    });
    let inicio = Instant::now();
    // FFmpeg informa cada medio segundo; ahí se mira también si hay que parar.
    for linea in BufReader::new(hijo.stdout.take().expect("stdout es una tubería")).lines().map_while(Result::ok) {
        if CANCELADO.load(Relaxed) {
            let _ = hijo.kill();
        }
        let us = linea.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok());
        if let (Some(us), Some(total)) = (us, duracion) {
            mostrar_avance(us / 1e6 / total, inicio);
        }
    }
    if duracion.is_some() && !VENTANA.load(Relaxed) && io::stdout().is_terminal() {
        print!("\r{:40}\r", "");
    }
    let estado = hijo.wait().map_err(|e| format!("No se pudo ejecutar FFmpeg: {e}"))?;
    let err = errores.join().unwrap_or_default();
    if CANCELADO.load(Relaxed) {
        return Err("Cancelado.".into());
    }
    if !estado.success() {
        let lineas: Vec<&str> = err.lines().collect();
        return Err(format!("FFmpeg ha fallado:\n{}", lineas[lineas.len().saturating_sub(8)..].join("\n")));
    }
    Ok(err)
}

/// Como `ffmpeg`, pero escribe `destino`. Trabaja sobre un archivo provisional
/// para que un fallo o una cancelación no dejen nada a medias ni pisen lo que hubiera.
fn ffmpeg_a(ff: &Ff, dir: &Path, mut args: Vec<String>, destino: &Path, duracion: Option<f64>) -> Res<()> {
    let ext = destino.extension().unwrap_or_default().to_string_lossy();
    let provisional = destino.with_file_name(format!(".musika_{}.{ext}", std::process::id()));
    args.push(ruta(&provisional));
    let r = ffmpeg(ff, dir, &args, duracion).and_then(|_| {
        std::fs::rename(&provisional, destino).map_err(|e| format!("No se pudo escribir {}: {e}", destino.display()))
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&provisional);
    }
    r
}

#[derive(Default)]
struct Info {
    titulo: Option<String>,
    artista: Option<String>,
    duracion: Option<f64>,
    frecuencia: Option<u32>,
}

fn leer_info(ff: &Ff, entrada: &Path) -> Info {
    let mut info = Info::default();
    let Some(probe) = &ff.ffprobe else { return info };
    let Ok(r) = Command::new(probe)
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries"])
        .arg("stream=sample_rate:stream_tags=title,artist:format=duration:format_tags=title,artist")
        .args(["-of", "default=noprint_wrappers=1"])
        .arg(entrada)
        .stdin(Stdio::null())
        .output()
    else {
        return info;
    };
    for linea in String::from_utf8_lossy(&r.stdout).lines() {
        let Some((k, v)) = linea.split_once('=') else { continue };
        let v = v.trim();
        if v.is_empty() || v == "N/A" {
            continue;
        }
        match k.to_lowercase().as_str() {
            "sample_rate" => info.frecuencia = v.parse().ok(),
            "duration" => info.duracion = v.parse().ok(),
            "tag:title" => info.titulo = Some(v.to_string()),
            "tag:artist" => info.artista = Some(v.to_string()),
            _ => {}
        }
    }
    info
}

// ───────────────────────── Masterización ─────────────────────────

#[derive(Clone)]
struct Medida {
    i: f64,
    tp: f64,
    lra: f64,
}

/// Extrae un valor del bloque JSON que imprime el filtro loudnorm.
fn campo_json(texto: &str, clave: &str) -> Option<String> {
    let inicio = texto.rfind('{')?;
    let bloque = &texto[inicio..];
    let pos = bloque.find(&format!("\"{clave}\""))?;
    let resto = &bloque[pos + clave.len() + 2..];
    let resto = &resto[resto.find('"')? + 1..];
    Some(resto[..resto.find('"')?].to_string())
}

fn campo_num(texto: &str, clave: &str) -> Res<f64> {
    let v = campo_json(texto, clave).ok_or("No se pudo leer el análisis de sonoridad de FFmpeg.")?;
    let n: f64 = v.parse().map_err(|_| format!("Valor inesperado en el análisis ({clave} = {v})."))?;
    if !n.is_finite() {
        return Err("El audio parece estar en silencio: no se puede medir su sonoridad.".into());
    }
    Ok(n)
}

/// Mide la sonoridad, el pico real y el rango dinámico de la canción, después
/// de pasarla por `filtro` si se indica.
fn medir(ff: &Ff, tmp: &Path, entrada: &Path, filtro: Option<&str>) -> Res<Medida> {
    let previo = filtro.map(|f| format!("{f},")).unwrap_or_default();
    let mut args = vec!["-i".to_string(), ruta(entrada)];
    let medidor = format!("{previo}loudnorm=print_format=json");
    args.extend(["-map", "0:a:0", "-af", &medidor, "-f", "null", "-"].map(String::from));
    let salida = ffmpeg(ff, tmp, &args, None)?;
    Ok(Medida {
        i: campo_num(&salida, "input_i")?,
        tp: campo_num(&salida, "input_tp")?,
        lra: campo_num(&salida, "input_lra")?,
    })
}

#[derive(PartialEq)]
enum Modo {
    /// Ganancia fija que llega al nivel de la plataforma.
    Fija,
    /// Ganancia fija que se queda corta para no superar el pico máximo.
    Limitada,
    /// Ganancia fija más un limitador de picos, para llegar al nivel a toda costa.
    Limitador,
    /// Sin tocar el volumen.
    SinAjuste,
}

struct Resultado {
    lufs: f64,
    pico: f64,
    ganancia: Option<f64>,
    modo: Modo,
}

fn codec_audio(formato: &str) -> Res<Vec<&'static str>> {
    Ok(match formato {
        "wav" => vec!["-c:a", "pcm_s24le"],
        "flac" => vec!["-c:a", "flac", "-sample_fmt", "s32", "-bits_per_raw_sample", "24"],
        "mp3" => vec!["-c:a", "libmp3lame", "-b:a", "320k"],
        "m4a" => vec!["-c:a", "aac", "-b:a", "256k"],
        _ => return Err(format!("Formato no válido «{formato}»: usa wav, flac, mp3 o m4a")),
    })
}

struct Destino<'a> {
    archivo: &'a Path,
    formato: &'a str,
    /// Frecuencia de muestreo; `None` conserva la del original.
    frecuencia: Option<u32>,
    etiquetas: &'a [(&'a str, &'a str)],
}

/// Ajusta la canción al objetivo y la escribe; sin objetivo no toca el volumen.
///
/// Lo normal es una ganancia fija: sube o baja todo por igual, sin tocar la
/// dinámica, hasta el nivel de la plataforma o hasta donde deje el pico
/// máximo (es lo mismo que hacen las plataformas al reproducir). Solo con
/// `forzar` se añade un limitador que recorta los picos que estorban.
fn ajustar(ff: &Ff, tmp: &Path, entrada: &Path, ob: Option<&Objetivo>, m: &Medida, d: &Destino, forzar: bool) -> Res<Resultado> {
    let (filtro, r) = match ob {
        None => (None, Resultado { lufs: m.i, pico: m.tp, ganancia: None, modo: Modo::SinAjuste }),
        Some(ob) if forzar && ob.lufs - m.i > ob.pico - m.tp => {
            let (filtro, r) = limitar(ff, tmp, entrada, ob, m, d.frecuencia.unwrap_or(48000))?;
            (Some(filtro), r)
        }
        Some(ob) => {
            let (necesaria, maxima) = (ob.lufs - m.i, ob.pico - m.tp);
            let g = necesaria.min(maxima);
            let modo = if necesaria <= maxima { Modo::Fija } else { Modo::Limitada };
            (Some(format!("volume={g:.2}dB")), Resultado { lufs: m.i + g, pico: m.tp + g, ganancia: Some(g), modo })
        }
    };
    let mut args = vec!["-i".to_string(), ruta(entrada)];
    args.extend(["-map", "0:a:0", "-vn", "-map_metadata", "0"].map(String::from));
    if let Some(f) = filtro {
        args.extend(["-af".to_string(), f]);
    }
    if let Some(f) = d.frecuencia {
        args.extend(["-ar".to_string(), f.to_string()]);
    }
    for (k, v) in d.etiquetas {
        args.extend(["-metadata".to_string(), format!("{k}={v}")]);
    }
    args.extend(codec_audio(d.formato)?.into_iter().map(String::from));
    ffmpeg_a(ff, tmp, args, d.archivo, None)?;
    Ok(r)
}

/// Busca la ganancia que, pasando por el limitador, deja la canción en el
/// nivel pedido. Limita a 192 kHz para controlar el pico real, no solo el de
/// las muestras.
fn limitar(ff: &Ff, tmp: &Path, entrada: &Path, ob: &Objetivo, m: &Medida, frecuencia: u32) -> Res<(String, Resultado)> {
    // El pico sube algo al volver a la frecuencia original, y cuánto depende de la
    // versión de FFmpeg: se empieza con 0,2 dB de margen y se corrige con lo medido.
    let mut techo = ob.pico - 0.2;
    let mut g = ob.lufs - m.i;
    let mut vuelta = 0;
    loop {
        let filtro = format!(
            "aresample=192000,volume={g:.2}dB,alimiter=limit={:.4}:attack=5:release=60:level=disabled,aresample={frecuencia}",
            10f64.powf(techo / 20.0)
        );
        let r = medir(ff, tmp, entrada, Some(&filtro))?;
        let falta = ob.lufs - r.i;
        let exceso = r.tp - ob.pico;
        vuelta += 1;
        if (falta.abs() < 0.1 && exceso <= 0.0) || vuelta == 6 {
            return Ok((filtro, Resultado { lufs: r.i, pico: r.tp, ganancia: Some(g), modo: Modo::Limitador }));
        }
        g += falta;
        if exceso > 0.0 {
            techo -= exceso + 0.1;
        }
    }
}

// ───────────────────────── Vídeo ─────────────────────────

struct Diseno {
    ancho: usize,
    alto: usize,
    disco: usize,
    disco_x: usize,
    disco_y: usize,
    panel: (usize, usize, usize, usize), // x, y, ancho, alto
    /// Zona útil dentro del panel: x y ancho.
    contenido: (usize, usize),
    centrado: bool,
    titulo_y: usize,
    titulo_max: f64,
    ondas: (usize, usize), // y, alto
    barra_y: usize,
}

/// Medidas de cada diseño. El vídeo es siempre horizontal, a 1920×1080.
fn diseno(estilo: &str) -> Res<Diseno> {
    Ok(match estilo {
        "tocadiscos" => Diseno {
            ancho: 1920, alto: 1080, disco: 820, disco_x: 90, disco_y: 130,
            panel: (1110, 290, 750, 560), contenido: (1162, 646), centrado: false,
            titulo_y: 352, titulo_max: 72.0, ondas: (560, 120), barra_y: 734,
        },
        // El disco centrado y los textos debajo, sin panel.
        "ondas" => Diseno {
            ancho: 1920, alto: 1080, disco: 600, disco_x: 660, disco_y: 130,
            panel: (0, 0, 0, 0), contenido: (560, 800), centrado: true,
            titulo_y: 806, titulo_max: 62.0, ondas: (0, 0), barra_y: 968,
        },
        _ => return Err(format!("Diseño no válido «{estilo}»: usa tocadiscos u ondas")),
    })
}

/// Busca una tipografía del sistema: (negrita para el título, normal para el resto).
fn buscar_fuentes(indicada: Option<&Path>) -> Res<Option<(PathBuf, PathBuf)>> {
    if let Some(f) = indicada {
        return if f.is_file() {
            Ok(Some((f.to_path_buf(), f.to_path_buf())))
        } else {
            Err(format!("No existe la fuente {}", f.display()))
        };
    }
    // De más moderna a más corriente.
    let pares: &[(&str, &str, &str)] = if cfg!(windows) {
        &[("", "segoeuib.ttf", "segoeui.ttf"), ("", "arialbd.ttf", "arial.ttf"), ("", "tahomabd.ttf", "tahoma.ttf")]
    } else {
        &[
            ("/usr/share/fonts/opentype/inter/", "Inter-Bold.otf", "Inter-Regular.otf"),
            ("/usr/share/fonts/truetype/inter/", "Inter-Bold.ttf", "Inter-Regular.ttf"),
            ("/usr/share/fonts/truetype/google-fonts/", "Poppins-Bold.ttf", "Poppins-Regular.ttf"),
            ("/usr/share/fonts/truetype/ubuntu/", "Ubuntu-B.ttf", "Ubuntu-R.ttf"),
            ("/usr/share/fonts/truetype/noto/", "NotoSans-Bold.ttf", "NotoSans-Regular.ttf"),
            ("/usr/share/fonts/truetype/liberation/", "LiberationSans-Bold.ttf", "LiberationSans-Regular.ttf"),
            ("/usr/share/fonts/truetype/liberation2/", "LiberationSans-Bold.ttf", "LiberationSans-Regular.ttf"),
            ("/usr/share/fonts/truetype/dejavu/", "DejaVuSans-Bold.ttf", "DejaVuSans.ttf"),
            ("/System/Library/Fonts/Supplemental/", "Arial Bold.ttf", "Arial.ttf"),
        ]
    };
    let carpeta_windows = PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into())).join("Fonts");
    for (carpeta, negrita, normal) in pares {
        let carpeta = if cfg!(windows) { carpeta_windows.clone() } else { PathBuf::from(carpeta) };
        let (n, r) = (carpeta.join(negrita), carpeta.join(normal));
        if n.is_file() {
            let r = if r.is_file() { r } else { n.clone() };
            return Ok(Some((n, r)));
        }
    }
    // Último recurso en Linux: preguntar a fontconfig.
    let fc = |patron: &str| {
        let r = Command::new("fc-match").args(["-f", "%{file}", patron]).output().ok()?;
        Some(PathBuf::from(String::from_utf8_lossy(&r.stdout).trim().to_string())).filter(|p| p.is_file())
    };
    Ok(fc("sans:bold").map(|n| {
        let r = fc("sans").unwrap_or_else(|| n.clone());
        (n, r)
    }))
}

fn recortar(texto: &str, max: usize) -> String {
    if texto.chars().count() <= max {
        texto.to_string()
    } else {
        let mut s: String = texto.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// Tamaño de letra para que `n` caracteres quepan en `ancho` píxeles.
fn cuerpo(ancho: usize, n: usize, min: f64, max: f64) -> u32 {
    (ancho as f64 / (0.62 * n.max(1) as f64)).clamp(min.min(max), max) as u32
}

struct Video<'a> {
    audio: &'a Path,
    destino: &'a Path,
    titulo: &'a str,
    artista: &'a str,
    duracion: Option<f64>,
}

fn mm_ss(segundos: f64) -> String {
    let t = segundos.round() as u64;
    format!("{:02}:{:02}", t / 60, t % 60)
}

fn crear_video(ff: &Ff, tmp: &Path, o: &Opciones, v: &Video) -> Res<()> {
    let d = diseno(&o.diseno)?;
    let con_ondas = o.diseno == "ondas";
    let lado = d.disco;
    let escribir = |nombre: &str, datos: &[u8]| {
        std::fs::write(tmp.join(nombre), datos).map_err(|e| format!("No se pudo escribir un archivo temporal: {e}"))
    };
    let png = |nombre: &str, w: usize, h: usize, px: &[u8]| {
        imagen::escribir_png(&tmp.join(nombre), w, h, px).map_err(|e| format!("No se pudo crear {nombre}: {e}"))
    };
    let caratula = match &o.caratula {
        Some(c) if !c.is_file() => return Err(format!("No existe la imagen {}", c.display())),
        Some(c) => Some(ruta(&absoluta(c)?)),
        None => None,
    };
    // Color de acento: el de la etiqueta, aclarado para que destaque sobre el fondo.
    let claro = |c: u8| (c as f64 + (255.0 - c as f64) * 0.45) as u8;
    let acento = [claro(o.color.0), claro(o.color.1), claro(o.color.2)];
    let acento_hex = format!("0x{:02X}{:02X}{:02X}", acento[0], acento[1], acento[2]);

    // Imágenes base. Cada diseño prepara las suyas y deja el fondo compuesto en [b3].
    let centro = (d.disco_x as f64 + lado as f64 / 2.0, d.disco_y as f64 + lado as f64 / 2.0, lado as f64 / 2.0);
    png("disco.png", lado, lado, &imagen::dibujar_disco(lado, o.color, 0.12))?;
    png("reflejo.png", lado, lado, &imagen::dibujar_reflejo(lado))?;
    let (cx, cw) = d.contenido;
    const PUNTO: usize = 18;
    png("punto.png", PUNTO, PUNTO, &imagen::dibujar_punto(PUNTO, acento))?;
    // Entradas de FFmpeg además del audio (0); se numeran al añadirlas. Las
    // fijas se leen una sola vez y se repiten en memoria, como [imN].
    let mut imagenes: Vec<(&str, bool)> = Vec::new(); // (archivo, es una imagen fija)
    let mut entrada = |archivo: &'static str, fija: bool| {
        imagenes.push((archivo, fija));
        imagenes.len()
    };
    let (dis, luz) = (entrada("DISCO", true), entrada("reflejo.png", true));
    let giro = o.rpm * std::f64::consts::TAU / 60.0;
    let girar_disco = format!("[im{dis}]{{filtro_disco}},rotate=a={giro:.5}*t:c=black@0:ow=iw:oh=ih[disco]");
    let mut usa_fondo_png = false;
    let escena = if con_ondas {
        // Ondas: tres franjas de onda (graves, medios, agudos) enrolladas en
        // anillos alrededor del disco, teñidas, con estela y resplandor.
        const TIRA: usize = 1280;
        const BANDAS: usize = 3;
        let banda = (lado as f64 * 0.20) as usize / 2 * 2;
        let ondas = imagen::preparar_ondas((d.ancho, d.alto), centro, o.color, TIRA, banda, BANDAS);
        let pgm = |nombre: &str, datos: &[u16]| {
            imagen::escribir_pgm16(&tmp.join(nombre), d.ancho, d.alto, datos)
                .map_err(|e| format!("No se pudo crear {nombre}: {e}"))
        };
        pgm("mapa_x.pgm", &ondas.mapa_x)?;
        pgm("mapa_y.pgm", &ondas.mapa_y)?;
        // El velo (viñeta y zona de textos) se aplica ya a los colores: una capa menos por fotograma.
        let mut colores = ondas.colores;
        let velo = imagen::dibujar_velo_ondas(d.ancho, d.alto, centro, d.titulo_y as f64);
        for (c, v) in colores.chunks_mut(4).zip(velo.chunks(4)) {
            for k in 0..3 {
                c[k] = (c[k] as u32 * (255 - v[3] as u32) / 255) as u8;
            }
        }
        png("colores.png", d.ancho, d.alto, &colores)?;
        let (mx, my) = (entrada("mapa_x.pgm", false), entrada("mapa_y.pgm", false));
        let col = entrada("colores.png", true);
        let onda = format!("showwaves=s={TIRA}x{banda}:mode=p2p:draw=full:rate=30:colors=white");
        format!(
            "[0:a]aformat=channel_layouts=mono,asplit=3[g1][g2][g3];\
             [g1]lowpass=f=250,volume=2,{onda}[o1];\
             [g2]highpass=f=250,lowpass=f=2000,volume=3,{onda}[o2];\
             [g3]highpass=f=2000,lowpass=f=9000,volume=4,{onda}[o3];\
             [o1][o2][o3]vstack=3,format=gbrp[tira];\
             [tira][{mx}:v][{my}:v]remap,format=gbrp[anillos];\
             [im{col}]format=gbrp[tinte];\
             [anillos][tinte]blend=all_mode=multiply:shortest=1,lagfun=decay=0.88,split[nitido][difuso];\
             [difuso]scale=iw/4:ih/4:flags=bilinear,gblur=sigma=3.5,scale={}:{}:flags=bilinear[halo];[nitido][halo]blend=all_mode=addition[b1];\
             {girar_disco};\
             [b1][disco]overlay={dx}:{dy}:format=auto[b2];\
             [b2][im{luz}]overlay={dx}:{dy}:format=auto[b3];",
            d.ancho, d.alto, dx = d.disco_x, dy = d.disco_y
        )
    } else {
        // Tocadiscos: fondo con chasis y panel, brazo y visualizador de barras.
        let panel = (d.panel.0 as f64, d.panel.1 as f64, d.panel.2 as f64, d.panel.3 as f64);
        let chasis = o.fondo == "tocadiscos";
        let mut fondo = imagen::dibujar_fondo(d.ancho, d.alto, o.color, centro, caratula.is_some(), panel, chasis);
        imagen::superponer(&mut fondo, d.ancho, &imagen::dibujar_brazo(centro, o.color, false));
        png("fondo.png", d.ancho, d.alto, &fondo)?;
        usa_fondo_png = true;
        let (bx, by, bl, brazo) = imagen::dibujar_brazo(centro, o.color, true);
        png("brazo.png", bl, bl, &brazo)?;
        // La aguja avanza por los surcos a lo largo de la canción. Se mueve tan
        // despacio que basta con recolocarla 6 veces por segundo.
        let (ai, af) = imagen::recorrido_brazo();
        let avance = v.duracion.map_or("0".to_string(), |t| format!("{ai:.5}+{:.5}*min(t/{t:.3}\\,1)", af - ai));

        // Del cuadro girado solo se usa la zona por la que pasa el brazo: mezclar menos es más rápido.
        let k = |f: f64| (f * centro.2) as i32;
        let (rx, ry, rw, rh) = (bl as i32 / 2 - k(1.0), bl as i32 / 2 - k(0.5), k(1.45), k(1.9));

        // Visualizador: el espectro de la canción, con dos columnas por barra
        // (barra y hueco) que se amplían sin suavizar.
        let (oy, oh) = d.ondas;
        const PASO: usize = 12; // 6 px de barra y 6 de hueco
        let barras = cw / PASO;
        let ancho_barras = barras * PASO;
        let mut args = vec!["-i".to_string(), ruta(v.audio)];
        args.extend(["-ac", "1", "-ar", &espectro::FRECUENCIA.to_string(), "-f", "f32le", "mono.pcm"].map(String::from));
        ffmpeg(ff, tmp, &args, None)?;
        let mono = std::fs::read(tmp.join("mono.pcm")).map_err(|e| format!("No se pudo leer un archivo temporal: {e}"))?;
        let mono: Vec<f32> = mono.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        // shortcut: unos 23 MB temporales por minuto; si molesta con sesiones de horas, pasarlo por una tubería.
        escribir("barras.gray", &espectro::dibujar(&espectro::niveles(&mono, barras), oh))?;
        let (fon, bra, bar) = (entrada("FONDO", true), entrada("brazo.png", true), entrada("barras.gray", false));
        format!(
            "{girar_disco};\
             [im{fon}][disco]overlay={dx}:{dy}:format=auto[b1];\
             [b1][im{luz}]overlay={dx}:{dy}:format=auto[b1b];\
             [im{bra}]fps=6,rotate=a={avance}:c=black@0:ow=iw:oh=ih,crop={rw}:{rh}:{rx}:{ry}[brazo];\
             [b1b][brazo]overlay={}:{}:format=auto[b2];\
             [{bar}:v]scale={ancho_barras}:{oh}:flags=neighbor[alfa];\
             color=c={acento_hex}:s={ancho_barras}x{oh}:r=30,format=rgba[tinta];\
             [tinta][alfa]alphamerge[barras];\
             [b2][barras]overlay={cx}:{oy}:format=auto[b3];",
            bx + rx,
            by + ry,
            dx = d.disco_x,
            dy = d.disco_y
        )
    };
    let punto = entrada("punto.png", true);

    // Tipografías: se copian a la carpeta temporal para referirlas por nombre
    // y no tener que escapar rutas (las de Windows llevan «:»).
    let (negrita, normal) = match buscar_fuentes(o.fuente.as_deref())? {
        Some((n, r)) => {
            for (origen, copia) in [(&n, "negrita.ttf"), (&r, "normal.ttf")] {
                std::fs::copy(origen, tmp.join(copia))
                    .map_err(|e| format!("No se pudo leer la fuente {}: {e}", origen.display()))?;
            }
            ("fontfile=negrita.ttf:", "fontfile=normal.ttf:")
        }
        None => ("", ""),
    };
    // Los textos van en archivos para no tener que escapar nada.
    let texto = |archivo: &str, contenido: &str, estilo: &str, cuerpo: u32, x: &str, y: &str| -> Res<String> {
        escribir(archivo, contenido.as_bytes())?;
        Ok(format!("drawtext=textfile={archivo}:{estilo}:fontsize={cuerpo}:x={x}:y={y}"))
    };
    let sombra = "shadowcolor=black@0.45:shadowx=0:shadowy=2";

    // Etiqueta central y fondo: con carátula, la carátula recortada en círculo
    // sobre el disco y desenfocada de fondo; sin ella, textos y manchas de color.
    let etiqueta = (lado as f64 * imagen::R_ETIQUETA * 0.9) as usize / 2 * 2;
    let (mut disco_listo, mut fondo_listo) = ("disco.png", "fondo.png");
    let mut filtro_disco = String::from("format=rgba");
    if let Some(caratula) = &caratula {
        let (r, agujero) = (etiqueta as f64 / 2.0, lado as f64 / 2.0 * (imagen::R_AGUJERO + 0.008));
        let grafo = format!(
            "[1:v]scale={etiqueta}:{etiqueta}:force_original_aspect_ratio=increase,crop={etiqueta}:{etiqueta},format=rgba,\
             geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':\
             a='255*clip({r}-hypot(X-{r},Y-{r}),0,1)*clip(hypot(X-{r},Y-{r})-{agujero},0,1)'[c];\
             [0:v]format=rgba[d];[d][c]overlay=(W-w)/2:(H-h)/2:format=auto"
        );
        let mut args: Vec<String> = ["-i", "disco.png", "-i", caratula].map(String::from).to_vec();
        args.extend(["-filter_complex", &grafo, "-frames:v", "1", "-update", "1", "disco2.png"].map(String::from));
        ffmpeg(ff, tmp, &args, None).map_err(|e| format!("No se pudo usar la carátula. {e}"))?;
        disco_listo = "disco2.png";

        if usa_fondo_png {
            let grafo = format!(
                "[1:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},gblur=sigma={s},\
                 eq=saturation=1.25,format=rgba[c];[c][0:v]overlay=format=auto",
                w = d.ancho,
                h = d.alto,
                s = d.ancho.max(d.alto) / 32
            );
            let mut args: Vec<String> = ["-i", "fondo.png", "-i", caratula].map(String::from).to_vec();
            args.extend(["-filter_complex", &grafo, "-frames:v", "1", "-update", "1", "fondo2.png"].map(String::from));
            ffmpeg(ff, tmp, &args, None).map_err(|e| format!("No se pudo usar la carátula. {e}"))?;
            fondo_listo = "fondo2.png";
        }
    } else {
        let lum = 0.299 * o.color.0 as f64 + 0.587 * o.color.1 as f64 + 0.114 * o.color.2 as f64;
        let tinta = if lum > 150.0 { "0x141414" } else { "white" };
        let t = recortar(v.titulo, 22);
        let ct = cuerpo(etiqueta * 4 / 5, t.chars().count(), 12.0, lado as f64 * 0.040);
        let y = format!("h/2-{}-text_h/2", lado as f64 * 0.085);
        let estilo = format!("{negrita}expansion=none:fontcolor={tinta}");
        filtro_disco += &format!(",{}", texto("e_titulo.txt", &t, &estilo, ct, "(w-text_w)/2", &y)?);
        if !v.artista.is_empty() {
            let a = recortar(v.artista, 26);
            let ca = cuerpo(etiqueta * 4 / 5, a.chars().count(), 10.0, lado as f64 * 0.028);
            let y = format!("h/2+{}-text_h/2", lado as f64 * 0.085);
            let estilo = format!("{normal}expansion=none:fontcolor={tinta}");
            filtro_disco += &format!(",{}", texto("e_artista.txt", &a, &estilo, ca, "(w-text_w)/2", &y)?);
        }
    }

    // Título y artista: alineados a la izquierda del panel o centrados en él.
    let x_texto = if d.centrado { format!("{}-text_w/2", cx + cw / 2) } else { cx.to_string() };
    let titulo = recortar(v.titulo, 40);
    let ct = cuerpo(cw, titulo.chars().count(), 34.0, d.titulo_max);
    let estilo = format!("{negrita}expansion=none:fontcolor=white:{sombra}");
    let mut textos = texto("titulo.txt", &titulo, &estilo, ct, &x_texto, &d.titulo_y.to_string())?;
    if !v.artista.is_empty() {
        let artista = recortar(v.artista, 48);
        let ca = cuerpo(cw, artista.chars().count(), 22.0, ct as f64 * 0.52);
        let y = d.titulo_y + ct as usize + 26;
        let estilo = format!("{normal}expansion=none:fontcolor={acento_hex}:{sombra}");
        textos += &format!(",{}", texto("artista.txt", &artista, &estilo, ca, &x_texto, &y.to_string())?);
    }

    // Barra de progreso con tirador, tiempo transcurrido y total.
    let py = d.barra_y;
    let mut barra = String::from("[b3]null[b4];");
    if let Some(dur) = v.duracion.filter(|t| *t > 1.0) {
        barra = format!(
            "color=c=white@0.20:s={cw}x4:r=30,format=rgba[pista];color=c={acento_hex}:s={cw}x4:r=30,format=rgba[avance];\
             [pista][avance]overlay=x='-w+w*t/{dur:.3}':y=0:format=auto[barra];\
             [b3][barra]overlay={cx}:{py}:format=auto[b3b];\
             [b3b][im{punto}]overlay=x='{cx}+{cw}*t/{dur:.3}-{m}':y={ty}:format=auto[b4];",
            m = PUNTO / 2,
            ty = py + 2 - PUNTO / 2
        );
        let estilo = format!("{normal}fontcolor=white@0.7:{sombra}");
        let y = (py + 24).to_string();
        // %{pts…} lo expande FFmpeg en cada fotograma.
        textos += &format!(",{}", texto("tiempo.txt", "%{pts:gmtime:0:%M\\:%S}", &estilo, 22, &cx.to_string(), &y)?);
        let estilo = format!("expansion=none:{estilo}");
        let x = format!("{}-text_w", cx + cw);
        textos += &format!(",{}", texto("total.txt", &mm_ss(dur), &estilo, 22, &x, &y)?);
    }

    let cierre = match v.duracion {
        Some(t) if t > 4.0 => format!(",fade=t=out:st={:.3}:d=1.5", t - 1.5),
        _ => String::new(),
    };
    let fijas: String = (imagenes.iter().enumerate())
        .filter(|(_, (_, fija))| *fija)
        .map(|(i, _)| format!("[{n}:v]loop=-1:1:0[im{n}];", n = i + 1))
        .collect();
    let grafo = format!(
        "{fijas}{}{barra}[b4]{textos},fade=t=in:d=0.8{cierre},scale=out_color_matrix=bt709:out_range=tv,format=yuv420p[v]",
        escena.replace("{filtro_disco}", &filtro_disco)
    );

    let mut args = vec!["-i".to_string(), ruta(v.audio)];
    for (archivo, _) in &imagenes {
        if archivo.ends_with(".gray") {
            let medida = format!("{}x{}", cw / 12 * 2, d.ondas.1);
            args.extend(["-f", "rawvideo", "-pix_fmt", "gray", "-s", &medida].map(String::from));
        }
        let archivo = match *archivo {
            "DISCO" => disco_listo,
            "FONDO" => fondo_listo,
            otro => otro,
        };
        args.extend(["-framerate", "30", "-i", archivo].map(String::from));
    }
    args.extend(["-filter_complex", &grafo, "-map", "[v]", "-map", "0:a:0"].map(String::from));
    // Ajustes de subida que recomienda YouTube: H.264 High progresivo, 2 fotogramas B,
    // GOP cerrado de medio segundo, 4:2:0, color BT.709, AAC-LC estéreo a 48 kHz y
    // 384 kbps, y MP4 con el índice al principio y sin listas de edición.
    // Compresión rápida pero con calidad de sobra: YouTube vuelve a comprimir. El tope de
    // 16 Mb/s (el doble de lo que pide YouTube) evita archivos enormes con las ondas.
    args.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf", "15", "-r", "30"].map(String::from));
    args.extend(["-maxrate", "16M", "-bufsize", "32M"].map(String::from));
    args.extend(["-profile:v", "high", "-bf", "2", "-g", "15", "-flags", "+cgop"].map(String::from));
    args.extend(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"].map(String::from));
    args.extend(["-color_range", "tv"].map(String::from));
    args.extend(["-c:a", "aac", "-b:a", "384k", "-ar", "48000", "-ac", "2"].map(String::from));
    args.extend(["-movflags", "+faststart", "-use_editlist", "0"].map(String::from));
    args.extend(["-metadata".to_string(), format!("title={}", v.titulo)]);
    if !v.artista.is_empty() {
        args.extend(["-metadata".to_string(), format!("artist={}", v.artista)]);
    }
    match v.duracion {
        Some(t) => args.extend(["-t".to_string(), format!("{t:.3}")]),
        None => args.push("-shortest".into()),
    }
    ffmpeg_a(ff, tmp, args, v.destino, v.duracion)
}

// ───────────────────────── Programa ─────────────────────────

fn ruta(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn absoluta(p: &Path) -> Res<PathBuf> {
    std::path::absolute(p).map_err(|e| format!("Ruta no válida {}: {e}", p.display()))
}

fn objetivos(o: &Opciones) -> Res<Vec<Objetivo>> {
    let mut lista: Vec<Objetivo> = Vec::new();
    for id in &o.plataformas {
        let elegidas: Vec<&Plataforma> = match id.as_str() {
            "" => continue,
            "todas" | "all" => PLATAFORMAS.iter().collect(),
            "applemusic" | "apple-music" => PLATAFORMAS.iter().filter(|p| p.id == "apple").collect(),
            otro => {
                let p = PLATAFORMAS.iter().find(|p| p.id == otro).ok_or_else(|| {
                    format!("Plataforma desconocida «{otro}». Usa --listar para ver las disponibles.")
                })?;
                vec![p]
            }
        };
        for p in elegidas {
            if !lista.iter().any(|x| x.id == p.id) {
                lista.push(Objetivo { id: p.id.into(), nombre: p.nombre.into(), lufs: p.lufs, pico: p.pico });
            }
        }
    }
    if o.lufs.is_some() || (o.pico.is_some() && lista.is_empty()) {
        lista.push(Objetivo {
            id: "personalizado".into(),
            nombre: "Personalizado".into(),
            lufs: o.lufs.unwrap_or(-14.0),
            pico: o.pico.unwrap_or(-1.0),
        });
    } else if let Some(pico) = o.pico {
        lista.iter_mut().for_each(|x| x.pico = pico);
    }
    for x in &lista {
        if !(-70.0..=-5.0).contains(&x.lufs) || !(-9.0..=0.0).contains(&x.pico) {
            return Err("Valores fuera de rango: --lufs admite de -70 a -5 y --pico de -9 a 0.".into());
        }
    }
    if lista.is_empty() {
        return Err("No se ha indicado ninguna plataforma.".into());
    }
    Ok(lista)
}

/// Nombre de archivo «Artista - Título», sin los caracteres que Windows o
/// Linux no admiten en un nombre.
fn nombre_archivo(artista: &str, titulo: &str) -> String {
    let limpio = |t: &str| -> String {
        let s: String = t.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c }).collect();
        s.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c| c == '.' || c == ' ').to_string()
    };
    let (a, t) = (limpio(artista), limpio(titulo));
    match (a.is_empty(), t.is_empty()) {
        (false, false) => format!("{a} - {t}"),
        (true, false) => t,
        (false, true) => a,
        (true, true) => "cancion".into(),
    }
}

/// Ruta de salida `nombre.ext` en `dir`; si coincide con el original, le añade «(musika)».
fn ruta_salida(dir: &Path, nombre: &str, ext: &str, entrada: &Path) -> PathBuf {
    let ruta = dir.join(format!("{nombre}.{ext}"));
    if ruta == entrada {
        dir.join(format!("{nombre} (musika).{ext}"))
    } else {
        ruta
    }
}

struct Temporal(PathBuf);
impl Drop for Temporal {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ejecutar(o: Opciones) -> Res<()> {
    let ff = localizar_ffmpeg()?;
    let entrada = absoluta(&o.entrada)?;
    if !entrada.is_file() {
        return Err(format!("No existe el archivo {}", entrada.display()));
    }
    codec_audio(&o.formato)?;
    diseno(&o.diseno)?;
    if o.fondo != "tocadiscos" && o.fondo != "liso" {
        return Err(format!("Fondo no válido «{}»: usa tocadiscos o liso", o.fondo));
    }
    if !(0.0..=120.0).contains(&o.rpm) {
        return Err("Valor fuera de rango: --rpm admite de 0 a 120.".into());
    }
    let lista = objetivos(&o)?;

    let dir = match &o.dir {
        Some(d) => absoluta(d)?,
        None => entrada.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")),
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("No se pudo crear la carpeta {}: {e}", dir.display()))?;
    let tmp = Temporal(std::env::temp_dir().join(format!("musika_{}", std::process::id())));
    std::fs::create_dir_all(&tmp.0).map_err(|e| format!("No se pudo crear la carpeta temporal: {e}"))?;

    let info = leer_info(&ff, &entrada);
    let base = entrada.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "cancion".into());
    let titulo = o.titulo.clone().or(info.titulo.clone()).unwrap_or_else(|| base.clone());
    let artista = o.artista.clone().or(info.artista.clone()).unwrap_or_default();
    // Los archivos se llaman «Artista - Título».
    let nombre = nombre_archivo(&artista, &titulo);
    // WAV y FLAC conservan la frecuencia del original; los formatos con pérdida van a 44,1 o 48 kHz.
    let frecuencia = match o.formato.as_str() {
        "wav" | "flac" => info.frecuencia,
        _ => Some(if info.frecuencia == Some(44100) { 44100 } else { 48000 }),
    };
    let mut etiquetas: Vec<(&str, &str)> = vec![("title", &titulo)];
    if !artista.is_empty() {
        etiquetas.push(("artist", &artista));
    }

    println!("Canción: {titulo}{}", if artista.is_empty() { String::new() } else { format!(" — {artista}") });
    println!("Analizando la sonoridad…");
    let m = medir(&ff, &tmp.0, &entrada, None)?;
    println!("  Original: {:.1} LUFS, pico {:.1} dBTP, rango {:.1} LU\n", m.i, m.tp, m.lra);

    let informe = |nombre: &str, r: &Resultado, destino: &Path| {
        let detalle = match (&r.modo, r.ganancia) {
            (Modo::SinAjuste, _) => "sin ajustar".to_string(),
            (Modo::Limitador, Some(g)) => format!("{g:+.1} dB con limitador"),
            (Modo::Limitada, Some(g)) => format!("{g:+.1} dB, al límite del pico"),
            (_, Some(g)) => format!("{g:+.1} dB"),
            _ => String::new(),
        };
        println!(
            "  ✔ {:<13} {:.1} LUFS, pico {:.1} dBTP ({detalle})  →  {}",
            nombre,
            r.lufs,
            r.pico,
            destino.display()
        );
    };

    let (mut limitada, mut limitador) = (false, false);
    let mut anotar = |r: &Resultado| {
        limitada |= r.modo == Modo::Limitada;
        limitador |= r.modo == Modo::Limitador;
    };
    if o.salida != Salida::Video {
        println!("Preparando el audio:");
        // Sin ajuste sale un solo archivo; con ajuste, uno por plataforma, y
        // solo si hay varias se distingue cada una en el nombre.
        let salidas: Vec<(String, &str, Option<&Objetivo>)> = if o.sin_ajuste {
            vec![(nombre.clone(), "Sin ajuste", None)]
        } else if lista.len() == 1 {
            vec![(nombre.clone(), lista[0].nombre.as_str(), Some(&lista[0]))]
        } else {
            lista.iter().map(|ob| (format!("{nombre} ({})", ob.nombre), ob.nombre.as_str(), Some(ob))).collect()
        };
        for (archivo, plataforma, ob) in salidas {
            let archivo = ruta_salida(&dir, &archivo, &o.formato, &entrada);
            let d = Destino { archivo: &archivo, formato: &o.formato, frecuencia, etiquetas: &etiquetas };
            let r = ajustar(&ff, &tmp.0, &entrada, ob, &m, &d, o.forzar)?;
            anotar(&r);
            informe(plataforma, &r, &archivo);
        }
    }

    if o.salida != Salida::Audio {
        // El audio del vídeo lleva el ajuste de Spotify (−14 LUFS, −1 dBTP, los
        // mismos valores que usa YouTube), salvo que se haya pedido no ajustar.
        let sp = PLATAFORMAS.iter().find(|p| p.id == "spotify").expect("Spotify está en la lista");
        let spotify = Objetivo { id: sp.id.into(), nombre: sp.nombre.into(), lufs: sp.lufs, pico: sp.pico };
        let ob = if o.sin_ajuste { None } else { Some(&spotify) };
        println!("Preparando el vídeo para YouTube:");
        let master = tmp.0.join("master.wav");
        let d = Destino { archivo: &master, formato: "wav", frecuencia: Some(48000), etiquetas: &[] };
        let r = ajustar(&ff, &tmp.0, &entrada, ob, &m, &d, o.forzar)?;
        anotar(&r);
        // La del WAV es exacta; la de un MP3 puede ser una estimación.
        let duracion = leer_info(&ff, &master).duracion.or(info.duracion);
        let destino = ruta_salida(&dir, &nombre, "mp4", &entrada);
        println!("  Dibujando el disco y codificando; puede tardar unos minutos…");
        let v = Video { audio: &master, destino: &destino, titulo: &titulo, artista: &artista, duracion };
        crear_video(&ff, &tmp.0, &o, &v)?;
        informe(if o.sin_ajuste { "Sin ajuste" } else { "Spotify" }, &r, &destino);
    }

    if limitada {
        println!(
            "\nNota: «al límite del pico» indica que la canción queda por debajo del nivel de la\n\
             plataforma porque subirla más superaría el pico máximo. La dinámica queda intacta, y\n\
             las plataformas tampoco la subirían más. Con --forzar-nivel se llega al nivel\n\
             rebajando los picos con un limitador."
        );
    }
    if limitador {
        println!(
            "\nNota: «con limitador» indica que, para llegar al nivel pedido, se han rebajado los picos\n\
             que lo impedían. El resto de la canción sube por igual."
        );
    }
    println!("\nListo.");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let guiado = args.is_empty();
    let resultado = if guiado { modo_guiado().map(Some) } else { parsear_args(&args) }
        .and_then(|o| o.map_or(Ok(()), ejecutar));
    let codigo = match resultado {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    };
    if guiado {
        // Si se abrió con doble clic, que la ventana no se cierre sin poder leer.
        preguntar("\nPulsa Intro para salir…");
    }
    std::process::exit(codigo);
}
