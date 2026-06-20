use anyhow::{Context, Result};
use clap::Parser;
use rodio::{OutputStream, Sink, Source};
use std::io::Read;
use std::sync::mpsc::{sync_channel, SyncSender, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const DAEMON_URL: &str = "http://127.0.0.1:7125";
const SAMPLE_RATE: u32 = 24000;

/// Minimum buffer before playback starts (150ms for stable playback)
const MIN_BUFFER_SAMPLES: usize = (SAMPLE_RATE * 150 / 1000) as usize;
/// Fade-in samples (10ms) to eliminate startup transient
const FADE_IN_SAMPLES: usize = 240;

#[derive(Parser)]
#[command(name = "speakturbo", about = "Ultra-fast TTS CLI", version)]
struct Args {
    /// Text to speak
    text: Option<String>,

    #[arg(short, long, default_value = "alba")]
    voice: String,

    #[arg(short, long)]
    output: Option<String>,

    /// Allow output to this directory (repeatable)
    #[arg(long)]
    allow_dir: Vec<String>,

    #[arg(long)]
    list_voices: bool,

    /// Quiet mode — minimal output
    #[arg(short, long)]
    quiet: bool,
}

fn resolve_path(raw: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};

    let path = if Path::new(raw).is_relative() {
        std::env::current_dir().unwrap_or_default().join(raw)
    } else {
        PathBuf::from(raw)
    };

    if let Ok(p) = std::fs::canonicalize(&path) {
        return p;
    }

    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut ancestor = path.clone();
    loop {
        if ancestor.exists() {
            let base = std::fs::canonicalize(&ancestor).unwrap_or(ancestor);
            let mut result = base;
            for component in tail.into_iter().rev() {
                result = result.join(component);
            }
            return result;
        }
        match ancestor.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                ancestor = ancestor.parent().map(|p| p.to_path_buf()).unwrap_or(ancestor);
            }
            None => break,
        }
    }
    path
}

fn load_allowed_dirs() -> Vec<std::path::PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return vec![];
    };
    let config_path = home.join(".speakturbo").join("config");
    let Ok(contents) = std::fs::read_to_string(&config_path) else {
        return vec![];
    };

    contents
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let expanded = if l.starts_with("~/") {
                home.join(&l[2..])
            } else if l == "~" {
                home.clone()
            } else {
                std::path::PathBuf::from(l)
            };
            if expanded.is_absolute() {
                Some(expanded)
            } else {
                None
            }
        })
        .collect()
}

fn validate_output_path(output: &str, extra_allowed: &[String]) -> Result<std::path::PathBuf> {
    use std::path::{Path, PathBuf};

    let resolved = resolve_path(output);
    let mut allowed: Vec<PathBuf> = vec![
        PathBuf::from("/tmp"),
        PathBuf::from("/var/tmp"),
        std::env::temp_dir(),
    ];

    if let Ok(cwd) = std::env::current_dir() {
        allowed.push(cwd);
    }
    if let Some(home) = dirs::home_dir() {
        allowed.push(home.join(".speakturbo"));
    }

    allowed.extend(load_allowed_dirs());
    for dir in extra_allowed {
        allowed.push(resolve_path(dir));
    }

    let allowed: Vec<PathBuf> = allowed
        .into_iter()
        .map(|d| std::fs::canonicalize(&d).unwrap_or(d))
        .collect();

    for allowed_dir in &allowed {
        if resolved.starts_with(allowed_dir) {
            return Ok(resolved);
        }
    }

    let parent_dir = resolved.parent().unwrap_or(Path::new("."));
    let allowed_display: Vec<String> = allowed
        .iter()
        .map(|p| format!("    {}", p.display()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    eprintln!("Error: Output path is outside allowed directories.\n");
    eprintln!("  Path: {}", resolved.display());
    eprintln!("\nAllowed directories:");
    for dir in &allowed_display {
        eprintln!("{}", dir);
    }
    eprintln!(
        "\nFix: use --allow-dir {} to allow this path for this call,\n\
         or add it to ~/.speakturbo/config for permanent access.",
        parent_dir.display()
    );
    std::process::exit(1);
}

fn main() -> Result<()> {
    let args = Args::parse();
    let start = Instant::now();

    if args.list_voices {
        println!("Voices: alba, marius, javert, jean, fantine, cosette, eponine, azelma");
        return Ok(());
    }

    let text = match args.text {
        Some(t) => t,
        None => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
    };

    if text.trim().is_empty() {
        eprintln!("Error: No text");
        std::process::exit(1);
    }

    let resolved_output = if let Some(ref output_path) = args.output {
        Some(validate_output_path(output_path, &args.allow_dir)?)
    } else {
        None
    };

    let url = format!(
        "{}/tts?text={}&voice={}",
        DAEMON_URL,
        urlencoding::encode(&text),
        urlencoding::encode(&args.voice)
    );

    let response = ureq::get(&url)
        .call()
        .context("Daemon not running (start with `speakturbo \"test\"`)")?;

    if let Some(resolved) = resolved_output {
        let mut file = std::fs::File::create(&resolved)?;
        std::io::copy(&mut response.into_reader(), &mut file)?;
        if !args.quiet {
            eprintln!("Saved: {}", resolved.display());
        }
    } else {
        stream_audio(response, start, args.quiet)?;
    }

    Ok(())
}

fn stream_audio(response: ureq::Response, start: Instant, quiet: bool) -> Result<()> {
    let (_stream, stream_handle) = OutputStream::try_default().context("No audio output device found")?;
    let sink = Sink::try_new(&stream_handle)?;

    let mut reader = response.into_reader();
    let mut header = [0u8; 44];
    reader.read_exact(&mut header)?;

    // Channel for streaming samples: sync_channel with a bounded capacity
    // prevents unbounded memory usage if the reader outpaces playback.
    let (tx, rx) = sync_channel::<i16>(SAMPLE_RATE); // ~1s buffer cap
    let reader_done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_done_clone = reader_done.clone();

    // Network reader thread
    let start_clone = start;
    thread::Builder::new()
        .name("net-reader".into())
        .spawn(move || {
            let mut chunk_buf = [0u8; 4096];
            let mut first = true;
            loop {
                match reader.read(&mut chunk_buf) {
                    Ok(0) => {
                        reader_done_clone.store(true, std::sync::atomic::Ordering::Release);
                        break;
                    }
                    Ok(n) => {
                        if first && !quiet {
                            eprintln!("⚡ {}ms", start_clone.elapsed().as_millis());
                            first = false;
                        }
                        for chunk in chunk_buf[..n].chunks_exact(2) {
                            let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
                            let _ = tx.send(sample); // ignore full-channel errors (best-effort)
                        }
                    }
                    Err(_) => {
                        reader_done_clone.store(true, std::sync::atomic::Ordering::Release);
                        break;
                    }
                }
            }
        })?;

    // Wait for minimal buffer before starting playback
    let rx_ref = &rx;
    let reader_done_ref = &*reader_done;
    let mut pre_buffer: Vec<i16> = Vec::with_capacity(MIN_BUFFER_SAMPLES);
    while pre_buffer.len() < MIN_BUFFER_SAMPLES {
        match rx_ref.try_recv() {
            Ok(sample) => pre_buffer.push(sample),
            Err(_) if reader_done_ref.load(std::sync::atomic::Ordering::Acquire) => break,
            Err(_) => thread::sleep(Duration::from_micros(200)),
        }
    }

    if !quiet {
        eprintln!("▶ {}ms", start.elapsed().as_millis());
    }

    // Create streaming source from channel + pre-buffer
    let source = ChannelSource {
        rx,
        reader_done: reader_done.clone(),
        pre_buffer,
        pre_buffer_idx: 0,
        samples_emitted: 0,
    };

    sink.append(source);
    sink.sleep_until_end();

    if !quiet {
        eprintln!("✓ {}ms", start.elapsed().as_millis());
    }

    Ok(())
}

/// Audio source that reads from a channel, with a pre-buffer for low-latency startup.
struct ChannelSource {
    rx: std::sync::mpsc::Receiver<i16>,
    reader_done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pre_buffer: Vec<i16>,
    pre_buffer_idx: usize,
    samples_emitted: usize,
}

impl Iterator for ChannelSource {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        // Drain pre-buffer first
        if self.pre_buffer_idx < self.pre_buffer.len() {
            let sample = self.pre_buffer[self.pre_buffer_idx];
            self.pre_buffer_idx += 1;
            let output = if self.samples_emitted < FADE_IN_SAMPLES {
                let factor = self.samples_emitted as f32 / FADE_IN_SAMPLES as f32;
                (sample as f32 * factor) as i16
            } else {
                sample
            };
            self.samples_emitted += 1;
            return Some(output);
        }

        // Read from channel
        loop {
            match self.rx.recv() {
                Ok(sample) => {
                    let output = if self.samples_emitted < FADE_IN_SAMPLES {
                        let factor = self.samples_emitted as f32 / FADE_IN_SAMPLES as f32;
                        (sample as f32 * factor) as i16
                    } else {
                        sample
                    };
                    self.samples_emitted += 1;
                    return Some(output);
                }
                Err(_) if self.reader_done.load(std::sync::atomic::Ordering::Acquire) => {
                    return None;
                }
                Err(_) => {
                    thread::sleep(Duration::from_micros(100));
                }
            }
        }
    }
}

impl Source for ChannelSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        1
    }
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

mod urlencoding {
    pub fn encode(s: &str) -> String {
        let mut r = String::with_capacity(s.len() * 2);
        for c in s.chars() {
            match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' | '~' => r.push(c),
                ' ' => r.push_str("%20"),
                _ => {
                    for b in c.to_string().as_bytes() {
                        r.push_str(&format!("%{:02X}", b));
                    }
                }
            }
        }
        r
    }
}
