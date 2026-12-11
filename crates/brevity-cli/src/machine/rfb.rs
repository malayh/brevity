use std::io::Cursor;

use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockEncrypt, KeyInit};
use des::Des;
use flate2::{Decompress, FlushDecompress};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::{ColorType, ImageEncoder, RgbaImage};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use brevity_core::machine_config::MachinePolicy;
use brevity_proto::machine::{
    machine_frame, MachineFrame, RpcError, ScreenInputRequest, StreamClose, StreamOpened, VncOpen,
};

use crate::machine::exec::DaemonStreamInput;
use crate::machine::net::pump_bidirectional;

pub struct RfbSessionInfo {
    pub width: u32,
    pub height: u32,
}

pub async fn probe_rfb_info(addr: &str, password: Option<&str>) -> Result<RfbSessionInfo, String> {
    let (_, w, h) = connect_rfb(addr, password).await?;
    Ok(RfbSessionInfo {
        width: w as u32,
        height: h as u32,
    })
}

pub async fn capture_rfb_rgba(
    addr: &str,
    password: Option<&str>,
) -> Result<(u32, u32, Vec<u8>), String> {
    let (mut stream, width, height) = connect_rfb(addr, password).await?;
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(format!("invalid framebuffer dimensions {w}x{h}"));
    }

    let mut set_pf = [0u8; 20];
    set_pf[0] = 0;
    set_pf[4] = 32;
    set_pf[5] = 24;
    set_pf[6] = 0;
    set_pf[7] = 1;
    set_pf[8..10].copy_from_slice(&255u16.to_be_bytes());
    set_pf[10..12].copy_from_slice(&255u16.to_be_bytes());
    set_pf[12..14].copy_from_slice(&255u16.to_be_bytes());
    set_pf[14] = 0;
    set_pf[15] = 8;
    set_pf[16] = 16;
    stream
        .write_all(&set_pf)
        .await
        .map_err(|e| format!("rfb SetPixelFormat failed: {e}"))?;

    let mut set_enc = Vec::with_capacity(16);
    set_enc.extend_from_slice(&[2u8, 0, 0, 3]);
    set_enc.extend_from_slice(&0i32.to_be_bytes());
    set_enc.extend_from_slice(&1i32.to_be_bytes());
    set_enc.extend_from_slice(&6i32.to_be_bytes());
    stream
        .write_all(&set_enc)
        .await
        .map_err(|e| format!("rfb SetEncodings failed: {e}"))?;

    let mut req = [0u8; 10];
    req[0] = 3;
    req[1] = 0;
    req[6..8].copy_from_slice(&width.to_be_bytes());
    req[8..10].copy_from_slice(&height.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("rfb FramebufferUpdateRequest failed: {e}"))?;

    let mut fb = vec![255u8; w * h * 4];
    let mut zlib = Decompress::new(true);

    loop {
        let mut msg_type = [0u8; 1];
        stream
            .read_exact(&mut msg_type)
            .await
            .map_err(|e| format!("rfb read message type failed: {e}"))?;
        match msg_type[0] {
            0 => {
                let mut hdr = [0u8; 3];
                stream
                    .read_exact(&mut hdr)
                    .await
                    .map_err(|e| format!("rfb update hdr failed: {e}"))?;
                let num_rects = u16::from_be_bytes([hdr[1], hdr[2]]);
                for _ in 0..num_rects {
                    let mut rhdr = [0u8; 12];
                    stream
                        .read_exact(&mut rhdr)
                        .await
                        .map_err(|e| format!("rfb rect hdr failed: {e}"))?;
                    let rx = u16::from_be_bytes([rhdr[0], rhdr[1]]) as usize;
                    let ry = u16::from_be_bytes([rhdr[2], rhdr[3]]) as usize;
                    let rw = u16::from_be_bytes([rhdr[4], rhdr[5]]) as usize;
                    let rh = u16::from_be_bytes([rhdr[6], rhdr[7]]) as usize;
                    let enc = i32::from_be_bytes([rhdr[8], rhdr[9], rhdr[10], rhdr[11]]);

                    match enc {
                        0 => {
                            let mut raw = vec![0u8; rw * rh * 4];
                            stream
                                .read_exact(&mut raw)
                                .await
                                .map_err(|e| format!("rfb raw rect failed: {e}"))?;
                            blit_rgbx(&mut fb, (w, h), (rx, ry, rw, rh), &raw);
                        }
                        1 => {
                            let mut pos = [0u8; 4];
                            stream
                                .read_exact(&mut pos)
                                .await
                                .map_err(|e| format!("rfb copyrect failed: {e}"))?;
                            let sx = u16::from_be_bytes([pos[0], pos[1]]) as usize;
                            let sy = u16::from_be_bytes([pos[2], pos[3]]) as usize;
                            let mut tmp = vec![0u8; rw * rh * 4];
                            for row in 0..rh {
                                if sy + row < h && sx + rw <= w {
                                    let src_off = ((sy + row) * w + sx) * 4;
                                    let dst_off = row * rw * 4;
                                    tmp[dst_off..dst_off + rw * 4]
                                        .copy_from_slice(&fb[src_off..src_off + rw * 4]);
                                }
                            }
                            blit_rgbx(&mut fb, (w, h), (rx, ry, rw, rh), &tmp);
                        }
                        6 => {
                            let mut len_b = [0u8; 4];
                            stream
                                .read_exact(&mut len_b)
                                .await
                                .map_err(|e| format!("rfb zlib len failed: {e}"))?;
                            let zlen = u32::from_be_bytes(len_b) as usize;
                            if zlen > 64 * 1024 * 1024 {
                                return Err("rfb zlib rectangle too large".to_owned());
                            }
                            let mut compressed = vec![0u8; zlen];
                            stream
                                .read_exact(&mut compressed)
                                .await
                                .map_err(|e| format!("rfb zlib data failed: {e}"))?;
                            let expected = rw * rh * 4;
                            let mut inflated = vec![0u8; expected];
                            let before_out = zlib.total_out();
                            zlib.decompress(&compressed, &mut inflated, FlushDecompress::Sync)
                                .map_err(|e| format!("rfb zlib inflate failed: {e}"))?;
                            let got = (zlib.total_out() - before_out) as usize;
                            if got >= expected {
                                blit_rgbx(&mut fb, (w, h), (rx, ry, rw, rh), &inflated);
                            }
                        }
                        other => {
                            return Err(format!("unsupported rfb encoding {other}"));
                        }
                    }
                }
                break;
            }
            1 => {
                let mut hdr = [0u8; 5];
                stream
                    .read_exact(&mut hdr)
                    .await
                    .map_err(|e| format!("rfb cmap failed: {e}"))?;
                let count = u16::from_be_bytes([hdr[3], hdr[4]]) as usize;
                let mut skip = vec![0u8; count * 6];
                stream
                    .read_exact(&mut skip)
                    .await
                    .map_err(|e| format!("rfb cmap skip failed: {e}"))?;
            }
            2 => {}
            3 => {
                let mut hdr = [0u8; 7];
                stream
                    .read_exact(&mut hdr)
                    .await
                    .map_err(|e| format!("rfb cut text failed: {e}"))?;
                let len = u32::from_be_bytes([hdr[3], hdr[4], hdr[5], hdr[6]]) as usize;
                let mut skip = vec![0u8; len.min(1024 * 1024)];
                stream
                    .read_exact(&mut skip)
                    .await
                    .map_err(|e| format!("rfb cut text skip failed: {e}"))?;
            }
            other => {
                return Err(format!("unexpected rfb server message {other}"));
            }
        }
    }

    Ok((width as u32, height as u32, fb))
}

pub async fn send_rfb_input(
    addr: &str,
    password: Option<&str>,
    req: &ScreenInputRequest,
) -> Result<(), String> {
    let (mut stream, width, height) = connect_rfb(addr, password).await?;
    let x = req.x.clamp(0, width.saturating_sub(1) as i32) as u16;
    let y = req.y.clamp(0, height.saturating_sub(1) as i32) as u16;
    let mask = button_mask(&req.button);

    match req.action.as_str() {
        "move" => {
            write_pointer(&mut stream, 0, x, y).await?;
        }
        "down" => {
            write_pointer(&mut stream, mask, x, y).await?;
        }
        "up" => {
            write_pointer(&mut stream, 0, x, y).await?;
        }
        "click" => {
            write_pointer(&mut stream, mask, x, y).await?;
            write_pointer(&mut stream, 0, x, y).await?;
        }
        "double_click" => {
            for _ in 0..2 {
                write_pointer(&mut stream, mask, x, y).await?;
                write_pointer(&mut stream, 0, x, y).await?;
            }
        }
        "drag" => {
            let tx = (req.x + req.delta_x).clamp(0, width.saturating_sub(1) as i32) as u16;
            let ty = (req.y + req.delta_y).clamp(0, height.saturating_sub(1) as i32) as u16;
            write_pointer(&mut stream, mask, x, y).await?;
            write_pointer(&mut stream, mask, tx, ty).await?;
            write_pointer(&mut stream, 0, tx, ty).await?;
        }
        "scroll" => {
            let steps = req.delta_y.unsigned_abs().clamp(1, 20);
            let scroll_bit = if req.delta_y < 0 { 1 << 3 } else { 1 << 4 };
            for _ in 0..steps {
                write_pointer(&mut stream, scroll_bit, x, y).await?;
                write_pointer(&mut stream, 0, x, y).await?;
            }
        }
        "type" => {
            for ch in req.text.chars() {
                let sym = char_to_keysym(ch);
                write_key(&mut stream, true, sym).await?;
                write_key(&mut stream, false, sym).await?;
            }
        }
        "key" => {
            let syms: Vec<u32> = req
                .keys
                .iter()
                .filter_map(|k| key_name_to_keysym(k))
                .collect();
            if syms.is_empty() {
                return Err("no valid keys provided".to_owned());
            }
            for &sym in &syms {
                write_key(&mut stream, true, sym).await?;
            }
            for &sym in syms.iter().rev() {
                write_key(&mut stream, false, sym).await?;
            }
        }
        other => {
            return Err(format!("unknown screen input action '{other}'"));
        }
    }
    stream
        .flush()
        .await
        .map_err(|e| format!("rfb flush failed: {e}"))?;
    Ok(())
}

pub fn encode_rgba_screenshot(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    format: &str,
    quality: u32,
    max_width: u32,
) -> Result<(Vec<u8>, String, u32, u32), String> {
    let img = RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "invalid rgba buffer dimensions".to_owned())?;
    let resized = if max_width > 0 && width > max_width {
        let new_h = ((height as u64 * max_width as u64) / width as u64).max(1) as u32;
        image::imageops::resize(&img, max_width, new_h, FilterType::Triangle)
    } else {
        img
    };
    let out_w = resized.width();
    let out_h = resized.height();
    let mut buf = Cursor::new(Vec::new());

    if format.eq_ignore_ascii_case("jpeg") || format.eq_ignore_ascii_case("jpg") {
        let q = quality.clamp(10, 100) as u8;
        let rgb = image::DynamicImage::ImageRgba8(resized).to_rgb8();
        let encoder = JpegEncoder::new_with_quality(&mut buf, q);
        encoder
            .write_image(rgb.as_raw(), out_w, out_h, ColorType::Rgb8.into())
            .map_err(|e| format!("jpeg encode failed: {e}"))?;
        Ok((buf.into_inner(), "image/jpeg".to_owned(), out_w, out_h))
    } else {
        let encoder = PngEncoder::new(&mut buf);
        encoder
            .write_image(resized.as_raw(), out_w, out_h, ColorType::Rgba8.into())
            .map_err(|e| format!("png encode failed: {e}"))?;
        Ok((buf.into_inner(), "image/png".to_owned(), out_w, out_h))
    }
}

pub async fn handle_vnc_stream(
    policy: MachinePolicy,
    stream_id: u64,
    initial_window: u32,
    req: VncOpen,
    mut rx: mpsc::Receiver<DaemonStreamInput>,
    tx: mpsc::Sender<MachineFrame>,
) {
    if !policy.screen.enabled {
        send_close(
            &tx,
            stream_id,
            Some(rpc_err(
                403,
                "screen_disabled",
                "screen access is disabled in machine.toml".to_owned(),
            )),
        )
        .await;
        return;
    }
    if !req.view_only && !policy.screen.allow_control {
        send_close(
            &tx,
            stream_id,
            Some(rpc_err(
                403,
                "screen_control_disabled",
                "screen.allow_control is false in machine.toml".to_owned(),
            )),
        )
        .await;
        return;
    }

    let addr = policy.screen.vnc_addr.clone();
    let stream = match TcpStream::connect(&addr).await {
        Ok(s) => s,
        Err(e) => {
            send_close(
                &tx,
                stream_id,
                Some(rpc_err(
                    502,
                    "vnc_dial_failed",
                    format!("connect vnc {addr} failed: {e}"),
                )),
            )
            .await;
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    let _ = tx
        .send(MachineFrame {
            body: Some(machine_frame::Body::StreamOpened(StreamOpened {
                stream_id,
                meta_json: format!(r#"{{"vnc_addr":"{addr}","view_only":{}}}"#, req.view_only),
            })),
        })
        .await;

    let (reader, writer) = stream.into_split();
    if !req.view_only {
        pump_bidirectional(stream_id, initial_window, reader, writer, rx, tx).await;
        return;
    }

    let (filtered_tx, filtered_rx) = mpsc::channel::<DaemonStreamInput>(64);
    tokio::spawn(async move {
        let mut filter = ViewOnlyRfbFilter::new();
        loop {
            let ev = tokio::select! {
                _ = filtered_tx.closed() => break,
                maybe = rx.recv() => match maybe {
                    Some(ev) => ev,
                    None => break,
                },
            };
            match ev {
                DaemonStreamInput::Data(bytes) => {
                    let clean = filter.feed(&bytes);
                    if !clean.is_empty()
                        && filtered_tx
                            .send(DaemonStreamInput::Data(clean))
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                other => {
                    if filtered_tx.send(other).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    pump_bidirectional(stream_id, initial_window, reader, writer, filtered_rx, tx).await;
}

enum RfbFilterStage {
    ClientVersion,
    SecurityType,
    VncAuthResponse,
    ClientInit,
    Messages,
}

struct ViewOnlyRfbFilter {
    stage: RfbFilterStage,
    buf: Vec<u8>,
}

impl ViewOnlyRfbFilter {
    fn new() -> Self {
        Self {
            stage: RfbFilterStage::ClientVersion,
            buf: Vec::new(),
        }
    }

    fn feed(&mut self, incoming: &[u8]) -> Vec<u8> {
        self.buf.extend_from_slice(incoming);
        let mut out = Vec::new();
        loop {
            match self.stage {
                RfbFilterStage::ClientVersion => {
                    if self.buf.len() < 12 {
                        break;
                    }
                    out.extend(self.buf.drain(..12));
                    self.stage = RfbFilterStage::SecurityType;
                }
                RfbFilterStage::SecurityType => {
                    if self.buf.is_empty() {
                        break;
                    }
                    let sec = self.buf.remove(0);
                    out.push(sec);
                    self.stage = if sec == 2 {
                        RfbFilterStage::VncAuthResponse
                    } else {
                        RfbFilterStage::ClientInit
                    };
                }
                RfbFilterStage::VncAuthResponse => {
                    if self.buf.len() < 16 {
                        break;
                    }
                    out.extend(self.buf.drain(..16));
                    self.stage = RfbFilterStage::ClientInit;
                }
                RfbFilterStage::ClientInit => {
                    if self.buf.is_empty() {
                        break;
                    }
                    out.push(self.buf.remove(0));
                    self.stage = RfbFilterStage::Messages;
                }
                RfbFilterStage::Messages => {
                    if self.buf.is_empty() {
                        break;
                    }
                    match self.buf[0] {
                        0 => {
                            if self.buf.len() < 20 {
                                break;
                            }
                            out.extend(self.buf.drain(..20));
                        }
                        2 => {
                            if self.buf.len() < 4 {
                                break;
                            }
                            let count = u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize;
                            let need = 4 + count * 4;
                            if self.buf.len() < need {
                                break;
                            }
                            out.extend(self.buf.drain(..need));
                        }
                        3 => {
                            if self.buf.len() < 10 {
                                break;
                            }
                            out.extend(self.buf.drain(..10));
                        }
                        4 => {
                            if self.buf.len() < 8 {
                                break;
                            }
                            self.buf.drain(..8);
                        }
                        5 => {
                            if self.buf.len() < 6 {
                                break;
                            }
                            self.buf.drain(..6);
                        }
                        6 => {
                            if self.buf.len() < 8 {
                                break;
                            }
                            let len = u32::from_be_bytes([
                                self.buf[4],
                                self.buf[5],
                                self.buf[6],
                                self.buf[7],
                            ]) as usize;
                            let need = 8 + len;
                            if self.buf.len() < need {
                                break;
                            }
                            self.buf.drain(..need);
                        }
                        _ => {
                            self.buf.remove(0);
                        }
                    }
                }
            }
        }
        out
    }
}

async fn connect_rfb(addr: &str, password: Option<&str>) -> Result<(TcpStream, u16, u16), String> {
    let mut stream = TcpStream::connect(addr)
        .await
        .map_err(|e| format!("vnc connect {addr} failed: {e}"))?;
    let _ = stream.set_nodelay(true);

    let mut ver = [0u8; 12];
    stream
        .read_exact(&mut ver)
        .await
        .map_err(|e| format!("rfb version read failed: {e}"))?;
    if !ver.starts_with(b"RFB ") {
        return Err("server did not send RFB banner".to_owned());
    }
    stream
        .write_all(b"RFB 003.008\n")
        .await
        .map_err(|e| format!("rfb version write failed: {e}"))?;

    let mut count_buf = [0u8; 1];
    stream
        .read_exact(&mut count_buf)
        .await
        .map_err(|e| format!("rfb sec count failed: {e}"))?;
    if count_buf[0] == 0 {
        return Err("rfb server rejected handshake".to_owned());
    }
    let mut sec_types = vec![0u8; count_buf[0] as usize];
    stream
        .read_exact(&mut sec_types)
        .await
        .map_err(|e| format!("rfb sec types failed: {e}"))?;

    if sec_types.contains(&1) {
        stream
            .write_all(&[1u8])
            .await
            .map_err(|e| format!("rfb select noauth failed: {e}"))?;
    } else if sec_types.contains(&2) {
        let pw = password.ok_or_else(|| "vnc server requires password".to_owned())?;
        stream
            .write_all(&[2u8])
            .await
            .map_err(|e| format!("rfb select vncauth failed: {e}"))?;
        let mut challenge = [0u8; 16];
        stream
            .read_exact(&mut challenge)
            .await
            .map_err(|e| format!("rfb challenge read failed: {e}"))?;
        let response = encrypt_vnc_challenge(&challenge, pw);
        stream
            .write_all(&response)
            .await
            .map_err(|e| format!("rfb challenge write failed: {e}"))?;
    } else {
        return Err(format!("unsupported rfb security types: {sec_types:?}"));
    }

    let mut sec_res = [0u8; 4];
    stream
        .read_exact(&mut sec_res)
        .await
        .map_err(|e| format!("rfb sec result failed: {e}"))?;
    if u32::from_be_bytes(sec_res) != 0 {
        return Err("rfb authentication failed".to_owned());
    }

    stream
        .write_all(&[1u8])
        .await
        .map_err(|e| format!("rfb ClientInit failed: {e}"))?;

    let mut init_hdr = [0u8; 24];
    stream
        .read_exact(&mut init_hdr)
        .await
        .map_err(|e| format!("rfb ServerInit failed: {e}"))?;
    let width = u16::from_be_bytes([init_hdr[0], init_hdr[1]]);
    let height = u16::from_be_bytes([init_hdr[2], init_hdr[3]]);
    let name_len =
        u32::from_be_bytes([init_hdr[20], init_hdr[21], init_hdr[22], init_hdr[23]]) as usize;
    let mut name_buf = vec![0u8; name_len.min(4096)];
    if !name_buf.is_empty() {
        stream
            .read_exact(&mut name_buf)
            .await
            .map_err(|e| format!("rfb desktop name read failed: {e}"))?;
    }

    Ok((stream, width, height))
}

fn encrypt_vnc_challenge(challenge: &[u8; 16], password: &str) -> [u8; 16] {
    let mut key = [0u8; 8];
    for (i, b) in password.as_bytes().iter().take(8).enumerate() {
        key[i] = b.reverse_bits();
    }
    let cipher = Des::new(GenericArray::from_slice(&key));
    let mut out = *challenge;
    cipher.encrypt_block(GenericArray::from_mut_slice(&mut out[0..8]));
    cipher.encrypt_block(GenericArray::from_mut_slice(&mut out[8..16]));
    out
}

fn blit_rgbx(fb: &mut [u8], dims: (usize, usize), rect: (usize, usize, usize, usize), src: &[u8]) {
    let (fb_w, fb_h) = dims;
    let (rx, ry, rw, rh) = rect;
    for row in 0..rh {
        let dy = ry + row;
        if dy >= fb_h {
            break;
        }
        for col in 0..rw {
            let dx = rx + col;
            if dx >= fb_w {
                break;
            }
            let s_off = (row * rw + col) * 4;
            let d_off = (dy * fb_w + dx) * 4;
            fb[d_off] = src[s_off];
            fb[d_off + 1] = src[s_off + 1];
            fb[d_off + 2] = src[s_off + 2];
            fb[d_off + 3] = 255;
        }
    }
}

fn button_mask(button: &str) -> u8 {
    match button.to_ascii_lowercase().as_str() {
        "middle" => 1 << 1,
        "right" => 1 << 2,
        _ => 1 << 0,
    }
}

async fn write_pointer(stream: &mut TcpStream, mask: u8, x: u16, y: u16) -> Result<(), String> {
    let mut msg = [0u8; 6];
    msg[0] = 5;
    msg[1] = mask;
    msg[2..4].copy_from_slice(&x.to_be_bytes());
    msg[4..6].copy_from_slice(&y.to_be_bytes());
    stream
        .write_all(&msg)
        .await
        .map_err(|e| format!("rfb pointer write failed: {e}"))
}

async fn write_key(stream: &mut TcpStream, down: bool, keysym: u32) -> Result<(), String> {
    let mut msg = [0u8; 8];
    msg[0] = 4;
    msg[1] = if down { 1 } else { 0 };
    msg[4..8].copy_from_slice(&keysym.to_be_bytes());
    stream
        .write_all(&msg)
        .await
        .map_err(|e| format!("rfb key write failed: {e}"))
}

fn char_to_keysym(ch: char) -> u32 {
    match ch {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        c if (c as u32) <= 0x00ff => c as u32,
        c => 0x0100_0000 | (c as u32),
    }
}

fn key_name_to_keysym(name: &str) -> Option<u32> {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "enter" | "return" => Some(0xff0d),
        "tab" => Some(0xff09),
        "escape" | "esc" => Some(0xff1b),
        "backspace" => Some(0xff08),
        "delete" | "del" => Some(0xffff),
        "space" => Some(0x0020),
        "up" => Some(0xff52),
        "down" => Some(0xff54),
        "left" => Some(0xff51),
        "right" => Some(0xff53),
        "home" => Some(0xff50),
        "end" => Some(0xff57),
        "pageup" => Some(0xff55),
        "pagedown" => Some(0xff56),
        "ctrl" | "control" => Some(0xffe3),
        "shift" => Some(0xffe1),
        "alt" | "option" => Some(0xffe9),
        "super" | "meta" | "cmd" | "command" => Some(0xffeb),
        "f1" => Some(0xffbe),
        "f2" => Some(0xffbf),
        "f3" => Some(0xffc0),
        "f4" => Some(0xffc1),
        "f5" => Some(0xffc2),
        "f6" => Some(0xffc3),
        "f7" => Some(0xffc4),
        "f8" => Some(0xffc5),
        "f9" => Some(0xffc6),
        "f10" => Some(0xffc7),
        "f11" => Some(0xffc8),
        "f12" => Some(0xffc9),
        _ => {
            let mut chars = name.chars();
            let first = chars.next()?;
            if chars.next().is_none() {
                Some(char_to_keysym(first))
            } else {
                None
            }
        }
    }
}

async fn send_close(tx: &mpsc::Sender<MachineFrame>, stream_id: u64, error: Option<RpcError>) {
    let _ = tx
        .send(MachineFrame {
            body: Some(machine_frame::Body::StreamClose(StreamClose {
                stream_id,
                error,
            })),
        })
        .await;
}

fn rpc_err(status_code: u32, code: &str, message: String) -> RpcError {
    RpcError {
        status_code,
        code: code.to_owned(),
        errno: 0,
        message,
    }
}
