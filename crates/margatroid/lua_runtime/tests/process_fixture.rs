//! Standalone std-only child for exercising real process pipes without a shell.
use std::io::{self, Read, Write};
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().expect("fixture mode");
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    match mode.as_str() {
        "print" => out.write_all(args.next().unwrap().as_bytes())?,
        "binary" => {
            let mut bytes = [0; 4];
            io::stdin().read_exact(&mut bytes)?;
            out.write_all(&bytes)?;
            err.write_all(&bytes)?;
        }
        "bulk" => {
            let mut bytes = vec![0; 65536];
            io::stdin().read_exact(&mut bytes)?;
            out.write_all(&bytes)?;
            out.flush()?;
            let pattern: Vec<_> = (0..=255u8).cycle().take(bytes.len()).collect();
            err.write_all(&pattern)?;
            return Ok(ExitCode::from(7));
        }
        "split" => {
            out.write_all(&[b'a'; 256])?;
            err.write_all(&[b'b'; 256])?;
        }
        "hold" => std::thread::sleep(std::time::Duration::from_secs(60)),
        "stream" => {
            let mut input = io::stdin().lock();
            let mut buffer = [0; 4096];
            loop {
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buffer[..n])?;
                out.flush()?;
            }
        }
        "cwd" => {
            writeln!(
                out,
                "{}",
                std::env::current_dir()?.canonicalize()?.display()
            )?;
            writeln!(out, "{}", args.next().unwrap())?;
        }
        _ => panic!("unknown fixture mode: {mode}"),
    }
    out.flush()?;
    Ok(ExitCode::SUCCESS)
}
