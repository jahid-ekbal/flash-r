use flash_r_common::ipc::{IPC_PIPE_NAME, IpcRequest, IpcResponse};
use flash_r_common::to_wide;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::core::PCWSTR;

pub struct IpcEnvelope {
    pub req: IpcRequest,
    pub reply: Sender<IpcResponse>,
}

pub fn spawn_ipc_server(stop_flag: Arc<AtomicBool>) -> Receiver<IpcEnvelope> {
    let (tx, rx) = channel::<IpcEnvelope>();
    std::thread::Builder::new()
        .name("flash-r-ipc".to_string())
        .spawn(move || {
            let pipe_w = to_wide(IPC_PIPE_NAME);
            while !stop_flag.load(Ordering::Acquire) {
                let h: HANDLE = unsafe {
                    CreateNamedPipeW(
                        PCWSTR(pipe_w.as_ptr()),
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        PIPE_UNLIMITED_INSTANCES,
                        4096,
                        4096,
                        200,
                        None,
                    )
                };
                if h.is_invalid() {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                }
                let connected = unsafe { ConnectNamedPipe(h, None).is_ok() };
                if stop_flag.load(Ordering::Acquire) {
                    unsafe {
                        let _ = windows::Win32::Foundation::CloseHandle(h);
                    }
                    break;
                }
                let file = unsafe { std::fs::File::from_raw_handle(h.0 as _) };
                if !connected {
                    // ERROR_PIPE_CONNECTED still represents a valid client connection.
                }
                let tx_clone = tx.clone();
                let _ = handle_client(file, tx_clone);
            }
        })
        .ok();
    rx
}

fn handle_client(file: std::fs::File, tx: Sender<IpcEnvelope>) -> std::io::Result<()> {
    let mut reader = BufReader::new(file.try_clone()?);
    let mut writer = file;
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
        Ok(req) => {
            let (rtx, rrx) = channel();
            if tx.send(IpcEnvelope { req, reply: rtx }).is_ok() {
                rrx.recv_timeout(std::time::Duration::from_secs(3))
                    .unwrap_or_else(|_| IpcResponse::err("Engine timeout"))
            } else {
                IpcResponse::err("Engine shutting down")
            }
        }
        Err(e) => IpcResponse::err(format!("Invalid IPC request: {e}")),
    };
    let mut out = serde_json::to_string(&resp).unwrap_or_else(|_| "{\"ok\":false,\"message\":\"encode\"}".into());
    out.push('\n');
    writer.write_all(out.as_bytes())?;
    writer.flush()?;
    Ok(())
}
