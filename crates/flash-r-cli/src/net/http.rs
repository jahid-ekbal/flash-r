use flash_r_common::{USER_AGENT, to_wide};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTP_PORT, INTERNET_DEFAULT_HTTPS_PORT, URL_COMPONENTS,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

/// Pooled WinHTTP client reusing Windows Schannel TLS (zero rustls/OpenSSL bloat).
pub struct HttpClient {
    session: *mut std::ffi::c_void,
}

unsafe impl Send for HttpClient {}
unsafe impl Sync for HttpClient {}

impl HttpClient {
    pub fn new() -> Result<Self, String> {
        let ua = to_wide(USER_AGENT);
        let session = unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if session.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        unsafe {
            let _ = WinHttpSetTimeouts(session, 5_000, 10_000, 10_000, 20_000);
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
            let _ = WinHttpSetOption(
                Some(session),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy.to_ne_bytes()),
            );
        }
        Ok(Self { session })
    }

    pub fn get_bytes(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<(u32, Vec<u8>), String> {
        let parsed = crack_url(url)?;
        let host_w = to_wide(&parsed.host);
        let path_w = to_wide(&parsed.path_and_query);
        let method_w = to_wide("GET");

        unsafe {
            let conn = WinHttpConnect(self.session, PCWSTR(host_w.as_ptr()), parsed.port, 0);
            if conn.is_null() {
                return Err(format!("Failed to connect to {}", parsed.host));
            }
            let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = WinHttpOpenRequest(
                conn,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            );
            if req.is_null() {
                let _ = WinHttpCloseHandle(conn);
                return Err("WinHttpOpenRequest failed".to_string());
            }

            let mut hdr_buf = String::new();
            for (k, v) in extra_headers {
                hdr_buf.push_str(k);
                hdr_buf.push_str(": ");
                hdr_buf.push_str(v);
                hdr_buf.push_str("\r\n");
            }
            let hdr_slice: Option<&[u16]> = if hdr_buf.is_empty() {
                None
            } else {
                // leaked temporary removed immediately after call
                None
            };
            let hdr_w = if hdr_buf.is_empty() {
                Vec::new()
            } else {
                hdr_buf.encode_utf16().collect()
            };
            let hdr_opt = if hdr_w.is_empty() {
                hdr_slice
            } else {
                Some(hdr_w.as_slice())
            };

            let send_ok = WinHttpSendRequest(req, hdr_opt, None, 0, 0, 0).is_ok()
                && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
            if !send_ok {
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                return Err(format!("HTTP request failed for {url}"));
            }

            let status = query_u32_header(req, WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
            let mut out = Vec::new();
            let mut chunk = [0u8; 32 * 1024];
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(chunk.len());
                let mut read = 0u32;
                if WinHttpReadData(req, chunk.as_mut_ptr().cast(), to_read as u32, &mut read).is_err()
                    || read == 0
                {
                    break;
                }
                if out.len() + read as usize > max_bytes {
                    let keep = max_bytes.saturating_sub(out.len());
                    out.extend_from_slice(&chunk[..keep]);
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
            }

            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            Ok((status, out))
        }
    }

    pub fn get_string(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<String, String> {
        let (status, bytes) = self.get_bytes(url, extra_headers, max_bytes)?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status} for {url}"));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Fetch string with simple disk TTL cache inside `cache_dir`.
    pub fn get_string_cached(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        cache_dir: &Path,
        ttl: Duration,
        max_bytes: usize,
    ) -> Result<String, String> {
        let cache_file = cache_path_for(cache_dir, url);
        if let Ok(meta) = std::fs::metadata(&cache_file)
            && let Ok(modified) = meta.modified()
            && SystemTime::now().duration_since(modified).unwrap_or(Duration::MAX) < ttl
            && let Ok(text) = std::fs::read_to_string(&cache_file)
        {
            return Ok(text);
        }
        let body = self.get_string(url, extra_headers, max_bytes)?;
        let _ = std::fs::create_dir_all(cache_dir);
        let _ = std::fs::write(&cache_file, body.as_bytes());
        Ok(body)
    }

    /// Stream download directly to `<dest>.part`, then atomically move to `<dest>`.
    pub fn download_file<F>(
        &self,
        url: &str,
        dest: &Path,
        progress: F,
    ) -> Result<u64, String>
    where
        F: FnMut(u64, u64),
    {
        self.download_file_with_headers(url, dest, &[], progress)
    }

    pub fn download_file_with_headers<F>(
        &self,
        url: &str,
        dest: &Path,
        extra_headers: &[(&str, &str)],
        mut progress: F,
    ) -> Result<u64, String>
    where
        F: FnMut(u64, u64),
    {
        let parsed = crack_url(url)?;
        let host_w = to_wide(&parsed.host);
        let path_w = to_wide(&parsed.path_and_query);
        let method_w = to_wide("GET");

        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let part = dest.with_extension(format!(
            "{}.part",
            dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")
        ));

        unsafe {
            let conn = WinHttpConnect(self.session, PCWSTR(host_w.as_ptr()), parsed.port, 0);
            if conn.is_null() {
                return Err(format!("Failed to connect to {}", parsed.host));
            }
            let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = WinHttpOpenRequest(
                conn,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            );
            if req.is_null() {
                let _ = WinHttpCloseHandle(conn);
                return Err("WinHttpOpenRequest failed".to_string());
            }

            let mut hdr_buf = String::new();
            for (k, v) in extra_headers {
                hdr_buf.push_str(k);
                hdr_buf.push_str(": ");
                hdr_buf.push_str(v);
                hdr_buf.push_str("\r\n");
            }
            let hdr_w: Vec<u16> = if hdr_buf.is_empty() {
                Vec::new()
            } else {
                hdr_buf.encode_utf16().collect()
            };
            let hdr_opt = if hdr_w.is_empty() {
                None
            } else {
                Some(hdr_w.as_slice())
            };

            let ok = WinHttpSendRequest(req, hdr_opt, None, 0, 0, 0).is_ok()
                && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
            if !ok {
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                return Err(format!("Download request failed for {url}"));
            }

            let status = query_u32_header(req, WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
            if !(200..300).contains(&status) {
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                return Err(format!("Download HTTP {status} for {url}"));
            }
            let total = query_u32_header(req, WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(0) as u64;

            let mut file = match std::fs::File::create(&part) {
                Ok(f) => f,
                Err(e) => {
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    return Err(format!("Cannot create {}: {e}", part.display()));
                }
            };

            let mut written = 0u64;
            let mut chunk = [0u8; 64 * 1024];
            let mut failed = None;
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(chunk.len());
                let mut read = 0u32;
                if WinHttpReadData(req, chunk.as_mut_ptr().cast(), to_read as u32, &mut read).is_err()
                    || read == 0
                {
                    break;
                }
                if let Err(e) = file.write_all(&chunk[..read as usize]) {
                    failed = Some(e.to_string());
                    break;
                }
                written += read as u64;
                progress(written, total);
            }
            let _ = file.sync_all();
            drop(file);
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);

            if let Some(err) = failed {
                let _ = std::fs::remove_file(&part);
                return Err(format!("Download write error: {err}"));
            }
            if dest.exists() {
                let _ = std::fs::remove_file(dest);
            }
            std::fs::rename(&part, dest).map_err(|e| format!("Failed finalizing download: {e}"))?;
            let _ = SystemTime::now().duration_since(UNIX_EPOCH);
            Ok(written)
        }
    }
}

impl Drop for HttpClient {
    fn drop(&mut self) {
        if !self.session.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.session);
            }
        }
    }
}

struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn crack_url(url: &str) -> Result<ParsedUrl, String> {
    let w = to_wide(url);
    let mut host_buf = vec![0u16; 512];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 2048];
    let mut uc = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: windows::core::PWSTR(extra_buf.as_mut_ptr()),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };
    unsafe {
        WinHttpCrackUrl(&w[..w.len().saturating_sub(1)], 0, &mut uc)
            .map_err(|e| format!("Invalid URL '{url}': {e}"))?;
    }
    let host = String::from_utf16_lossy(&host_buf[..uc.dwHostNameLength as usize]);
    let path = String::from_utf16_lossy(&path_buf[..uc.dwUrlPathLength as usize]);
    let extra = String::from_utf16_lossy(&extra_buf[..uc.dwExtraInfoLength as usize]);
    let https = url.to_ascii_lowercase().starts_with("https://");
    let port = if uc.nPort != 0 {
        uc.nPort
    } else if https {
        INTERNET_DEFAULT_HTTPS_PORT
    } else {
        INTERNET_DEFAULT_HTTP_PORT
    };
    let pq = if path.is_empty() {
        format!("/{extra}")
    } else {
        format!("{path}{extra}")
    };
    Ok(ParsedUrl {
        https,
        host,
        port,
        path_and_query: pq,
    })
}

unsafe fn query_u32_header(req: *mut std::ffi::c_void, flag: u32) -> Option<u32> {
    let mut val = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            flag | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut val as *mut u32).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .is_ok()
    };
    ok.then_some(val)
}

fn cache_path_for(cache_dir: &Path, url: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    cache_dir.join(format!("http-{}.cache", &hex[..24]))
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn html_decode(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&#038;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#8217;", "'")
        .replace("&#8211;", "-")
        .replace("&#8212;", "—")
}

pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Infer a safe playable media extension from a URL (never returns `.php` / `.html`).
pub fn infer_media_ext(url: &str, default_ext: &str) -> String {
    let clean = url.split('?').next().unwrap_or(url).split('#').next().unwrap_or(url);
    if let Some(ext) = Path::new(clean).extension().and_then(|e| e.to_str()) {
        let lc = ext.to_ascii_lowercase();
        if matches!(
            lc.as_str(),
            "mp4" | "webm" | "mov" | "mkv" | "m4v" | "avi" | "wmv" | "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "apng"
        ) {
            return lc;
        }
    }
    default_ext.to_string()
}

pub fn provider_headers(url: &str) -> Vec<(&'static str, &'static str)> {
    if url.contains("moewalls.com") {
        vec![("Referer", "https://moewalls.com/")]
    } else if url.contains("steamcommunity.com") {
        vec![("Referer", "https://steamcommunity.com/")]
    } else {
        Vec::new()
    }
}
