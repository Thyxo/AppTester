//! Telefonens lyd: rå 16-bit stereo fra AirPlay-hjælperen til pc'ens højttaler.

use crate::h264::Rtp;
use std::{
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::Result,
};

const RATE: u32 = 44_100;

pub struct Speaker {
    pub port: u16,
    stop: Arc<AtomicBool>,
}
impl Drop for Speaker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    frames: u32,
}
impl Output {
    fn open() -> Result<Self> {
        // SAFETY: standardopsætning af WASAPI; formatet lever under Initialize.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient =
                devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000, // 200 ms plads; forsinkelsen holdes nede i write()
                0,
                &format,
                None,
            )?;
            let render = client.GetService()?;
            let frames = client.GetBufferSize()?;
            client.Start()?;
            Ok(Self { client, render, frames })
        }
    }
    fn write(&self, pcm: &[u8]) -> Result<()> {
        let count = (pcm.len() / 4) as u32;
        // SAFETY: GetBuffer giver plads til netop count rammer a 4 byte.
        unsafe {
            let waiting = self.client.GetCurrentPadding()?;
            // Hellere springe et øjeblik over end at lyden kommer bagefter billedet.
            if count == 0 || waiting > RATE / 8 || waiting + count > self.frames {
                return Ok(());
            }
            let out = std::slice::from_raw_parts_mut(self.render.GetBuffer(count)?, count as usize * 4);
            for (o, i) in out.chunks_exact_mut(2).zip(pcm.chunks_exact(2)) {
                (o[0], o[1]) = (i[1], i[0]);
            }
            self.render.ReleaseBuffer(count, 0)
        }
    }
}

impl Speaker {
    pub fn start(enabled: Arc<AtomicBool>) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(("127.0.0.1", 0))?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let port = socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        thread::Builder::new().name("lyd".into()).spawn(move || {
            // SAFETY: tråden får sit eget COM.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut output: Option<Output> = None;
            let mut bytes = vec![0u8; 65536];
            let mut quiet = 0;
            while !stopped.load(Ordering::Relaxed) {
                let Ok(length) = socket.recv(&mut bytes) else {
                    quiet += 1;
                    if quiet > 25 {
                        output = None; // slip højttaleren efter 5 sekunders stilhed
                    }
                    continue;
                };
                quiet = 0;
                if !enabled.load(Ordering::Relaxed) {
                    output = None;
                    continue;
                }
                let Ok(packet) = Rtp::parse(&bytes[..length]) else { continue };
                if output.is_none() {
                    output = Output::open().ok();
                }
                // Skifter højttaleren (fx hovedtelefoner), åbnes den igen ved næste pakke.
                if output.as_ref().is_some_and(|o| o.write(packet.payload).is_err()) {
                    output = None;
                }
            }
        })?;
        Ok(Self { port, stop })
    }
}
