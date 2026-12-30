use tauri::Url;

// Only accept a private, per-launch bridge URL. A normal window.open, an
// embedded resource or a redirect must not trigger the system URL handler.
pub fn destination(request: &Url, bridge: &Url) -> Option<Url> {
    let mut base = request.clone();
    base.set_query(None);
    if &base != bridge {
        return None;
    }
    let mut fields = request.query_pairs();
    let (key, value) = fields.next()?;
    if key != "url" || fields.next().is_some() {
        return None;
    }
    let url = Url::parse(&value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[cfg(not(windows))]
pub fn open(url: &Url) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let launcher = "/usr/bin/open";
    #[cfg(not(target_os = "macos"))]
    let launcher = "xdg-open";
    let status = std::process::Command::new(launcher)
        .arg(url.as_str())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{launcher}: {status}"))
    }
}

#[cfg(windows)]
pub fn open(url: &Url) -> Result<(), String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let target: Vec<u16> = url.as_str().encode_utf16().chain([0]).collect();
    // One NUL-terminated URL, never a command line passed through cmd.exe.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW: {result}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_bridge_checks_route_and_preserves_links() {
        let bridge = Url::parse("http://127.0.0.1:3939/__desktop/browse/nonce").unwrap();
        let request = |href: &str| {
            let mut url = bridge.clone();
            url.query_pairs_mut().append_pair("url", href);
            url
        };
        for href in [
            "https://example.org/a?x=1&b=%20+c#part",
            "http://127.0.0.1:3939/%2Fproject/中文.pdf",
        ] {
            let expected = Url::parse(href).unwrap();
            assert_eq!(destination(&request(href), &bridge), Some(expected.clone()));
            assert_eq!(destination(&expected, &bridge), None);
        }
        for href in [
            "file:///tmp/a",
            "javascript:alert(1)",
            "data:text/html,x",
            "custom:app",
            "https://me@example.org",
            "//example.org",
        ] {
            assert_eq!(destination(&request(href), &bridge), None);
        }
        let valid = request("https://example.org/");
        for other in [
            valid.as_str().replace("nonce", "other"),
            valid.as_str().replace("3939", "3940"),
            format!("{valid}&url=extra"),
        ] {
            assert_eq!(destination(&Url::parse(&other).unwrap(), &bridge), None);
        }
    }
}
