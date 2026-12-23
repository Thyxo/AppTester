//! H.264 til billede: Media Foundation på grafikkortet, og farverne om til BGRA med videoprocessoren.
//! Billederne deles med vinduet gennem tre delte teksturer, så dekoderen aldrig venter på tegningen.

use crate::h264::{EncodedFrame, h264_info};
use std::{
    mem::ManuallyDrop,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HMODULE},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIKeyedMutex, IDXGIResource},
        },
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{Interface, Result},
};

pub fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    for (kind, flags) in [(D3D_DRIVER_TYPE_HARDWARE, flags), (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)] {
        // SAFETY: alle ud-pegepinde er gyldige under kaldet.
        let made = unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        if made.is_ok() {
            break;
        }
    }
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(windows::core::Error::from_win32()),
    }
}

/// Låser en delt tekstur. AcquireSync svarer "succes" ved timeout, så koden skal tjekkes rå.
pub struct Held<'a>(&'a IDXGIKeyedMutex);
impl<'a> Held<'a> {
    pub fn take(mutex: &'a IDXGIKeyedMutex, ms: u32) -> Option<Self> {
        // SAFETY: et gyldigt COM-objekt og dets egen metodetabel.
        let code = unsafe { (Interface::vtable(mutex).AcquireSync)(Interface::as_raw(mutex), 0, ms) };
        (code.0 == 0).then_some(Self(mutex))
    }
}
impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: låsen blev taget i take().
        unsafe {
            let _ = self.0.ReleaseSync(0);
        }
    }
}

struct Slot {
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    handle: HANDLE,
}
// SAFETY: D3D11-enheden er flertrådsbeskyttet, og hver tekstur har sin egen lås.
unsafe impl Send for Slot {}

#[derive(Default)]
struct Slots {
    list: Vec<Slot>,
    generation: u64,
    width: u32,
    height: u32,
    latest: Option<usize>,
}

/// Det vinduet skal bruge for at tegne det nyeste billede.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Latest {
    pub generation: u64,
    pub index: usize,
    pub handle: HANDLE,
    pub width: u32,
    pub height: u32,
}

pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub struct Video {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    slots: Mutex<Slots>,
    pub frames: AtomicU64,
    /// Tid brugt på at afkode det sidste billede, i mikrosekunder.
    pub decode_us: AtomicU64,
    changed: OnceLock<Box<dyn Fn() + Send + Sync>>,
}
// SAFETY: enheden er sat til flertrådsbeskyttelse i new(); COM-objekterne er frie af tråde (MTA).
unsafe impl Send for Video {}
unsafe impl Sync for Video {}

impl Video {
    pub fn new() -> Result<Self> {
        let (device, context) = create_device()?;
        // SAFETY: almindelige COM-kald på en ny enhed.
        unsafe {
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        }
        Ok(Self {
            device,
            context,
            slots: Mutex::default(),
            frames: AtomicU64::new(0),
            decode_us: AtomicU64::new(0),
            changed: OnceLock::new(),
        })
    }
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.changed.set(Box::new(f));
    }
    fn notify(&self) {
        if let Some(f) = self.changed.get() {
            f();
        }
    }
    pub fn latest(&self) -> Option<Latest> {
        let s = self.slots.lock().unwrap();
        let index = s.latest?;
        Some(Latest { generation: s.generation, index, handle: s.list[index].handle, width: s.width, height: s.height })
    }
    /// Telefonen er væk: vis ikke det gamle billede.
    pub fn clear(&self) {
        self.slots.lock().unwrap().latest = None;
        self.notify();
    }

    fn make_slots(&self, width: u32, height: u32) -> Result<Vec<Slot>> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
        };
        (0..3)
            .map(|_| {
                let mut texture = None;
                // SAFETY: beskrivelsen er udfyldt, og ud-pegepinden er gyldig.
                unsafe {
                    self.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                    let texture = texture.unwrap();
                    let handle = texture.cast::<IDXGIResource>()?.GetSharedHandle()?;
                    Ok(Slot { mutex: texture.cast()?, texture, handle })
                }
            })
            .collect()
    }

    /// Lader `draw` skrive i en ledig tekstur og gør den til det nyeste billede.
    fn publish(&self, width: u32, height: u32, draw: impl FnOnce(&ID3D11Texture2D) -> Result<()>) -> Result<()> {
        let mut s = self.slots.lock().unwrap();
        if (s.width, s.height) != (width, height) || s.list.is_empty() {
            let list = self.make_slots(width, height)?;
            *s = Slots { list, generation: s.generation + 1, width, height, latest: None };
        }
        let order = (1..=s.list.len()).map(|i| (s.latest.unwrap_or(0) + i) % s.list.len());
        for index in order {
            if s.latest == Some(index) {
                continue;
            }
            let slot = &s.list[index];
            let Some(held) = Held::take(&slot.mutex, 0) else { continue };
            draw(&slot.texture)?;
            drop(held);
            s.latest = Some(index);
            break;
        }
        drop(s);
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.notify();
        Ok(())
    }

    /// Kopi af det, telefonen viser nu.
    pub fn snapshot(&self) -> Option<Shot> {
        let s = self.slots.lock().unwrap();
        let slot = &s.list[s.latest?];
        let desc = D3D11_TEXTURE2D_DESC {
            Width: s.width,
            Height: s.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        // SAFETY: kopien har samme størrelse og format, og rækkerne læses inden for RowPitch * højde.
        unsafe {
            let mut staging = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
            let staging = staging?;
            {
                let _held = Held::take(&slot.mutex, 200)?;
                self.context.CopyResource(&staging, &slot.texture);
            }
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).ok()?;
            let (w, h) = (s.width as usize, s.height as usize);
            let mut bgra = vec![255u8; w * h * 4];
            for y in 0..h {
                let row = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), w * 4);
                bgra[y * w * 4..][..w * 4].copy_from_slice(row);
            }
            self.context.Unmap(&staging, 0);
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Some(Shot { width: s.width, height: s.height, bgra })
        }
    }
}

struct Processor {
    size: (u32, u32),
    source: (u32, u32),
    full_range: bool,
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}
impl Processor {
    fn new(video: &Video, size: (u32, u32), source: (u32, u32), full_range: bool) -> Result<Self> {
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: source.0,
            InputHeight: source.1,
            OutputFrameRate: rate,
            OutputWidth: size.0,
            OutputHeight: size.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: COM-kald med udfyldte strukturer; rektanglet lever under kaldet.
        unsafe {
            let device: ID3D11VideoDevice = video.device.cast()?;
            let context: ID3D11VideoContext1 = video.context.cast()?;
            let enumerator = device.CreateVideoProcessorEnumerator(&content)?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            let color = if full_range {
                DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709
            } else {
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
            };
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, color);
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            // Dekoderen runder op til hele blokke (fx 1088); kun det rigtige billede skal med.
            let rect = windows::Win32::Foundation::RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&rect));
            Ok(Self { size, source, full_range, device, context, enumerator, processor })
        }
    }
    fn blit(&self, input: &ID3D11Texture2D, slice: u32, output: &ID3D11Texture2D) -> Result<()> {
        let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice },
            },
        };
        let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        // SAFETY: visningerne lever, til Blt er kaldt, og frigives lige efter.
        unsafe {
            let (mut iv, mut ov) = (None, None);
            self.device.CreateVideoProcessorInputView(input, &self.enumerator, &in_desc, Some(&mut iv))?;
            self.device.CreateVideoProcessorOutputView(output, &self.enumerator, &out_desc, Some(&mut ov))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(iv),
                ..Default::default()
            };
            let done = self.context.VideoProcessorBlt(&self.processor, ov.as_ref(), 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            done
        }
    }
}

pub struct Decoder {
    transform: Option<IMFTransform>,
    manager: IMFDXGIDeviceManager,
    processor: Option<Processor>,
    sps: Vec<u8>,
    info: (u32, u32, bool),
    annexb: Vec<u8>,
    ticks: i64,
}

impl Decoder {
    /// Kaldes på dekoder-tråden, efter at COM er startet der.
    pub fn new(video: &Video) -> Result<Self> {
        // SAFETY: MF startes én gang pr. tråd-ejer; manageren får vores egen enhed.
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&video.device, token)?;
            Ok(Self {
                transform: None,
                manager,
                processor: None,
                sps: vec![],
                info: (0, 0, false),
                annexb: vec![],
                ticks: 0,
            })
        }
    }

    pub fn reset(&mut self) {
        self.transform = None;
        self.sps.clear();
    }

    fn open(&self) -> Result<IMFTransform> {
        // SAFETY: almindelig opsætning af Microsofts H.264-dekoder.
        unsafe {
            let t: IMFTransform = CoCreateInstance(&CMSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(a) = t.GetAttributes() {
                let _ = a.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
                let _ = a.SetUINT32(&CODECAPI_AVDecNumWorkerThreads, 1);
            }
            t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, self.manager.as_raw() as usize)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, ((self.info.0 as u64) << 32) | self.info.1 as u64)?;
            input.SetUINT64(&MF_MT_FRAME_RATE, (60 << 32) | 1)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            // iPhonen sender aldrig billeder i en anden rækkefølge, så dekoderen skal ikke vente på det.
            input.SetUINT32(&MF_MT_VIDEO_NO_FRAME_ORDERING, 1)?;
            t.SetInputType(0, &input, 0)?;
            Self::choose_output(&t)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(t)
        }
    }

    fn choose_output(t: &IMFTransform) -> Result<()> {
        // SAFETY: typerne ejes af COM og læses kun.
        unsafe {
            for i in 0.. {
                let kind = t.GetOutputAvailableType(0, i)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    return t.SetOutputType(0, &kind, 0);
                }
            }
        }
        Ok(())
    }

    pub fn decode(&mut self, video: &Video, frame: &EncodedFrame<'_>) -> std::result::Result<(), String> {
        if frame.sps.is_empty() || frame.pps.is_empty() {
            return Ok(());
        }
        if frame.sps != self.sps {
            self.info = h264_info(frame.sps).map_err(|e| format!("{e:?}"))?;
            self.sps = frame.sps.to_vec();
            self.transform = None;
            crate::log!("video {}x{} fuldt farveområde: {}", self.info.0, self.info.1, self.info.2);
        }
        let started = Instant::now();
        let result = self.decode_inner(video, frame);
        video.decode_us.store(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        if let Err(e) = &result {
            self.transform = None;
            return Err(format!("dekoder: {} ({:#x})", e.message(), e.code().0));
        }
        Ok(())
    }

    fn decode_inner(&mut self, video: &Video, frame: &EncodedFrame<'_>) -> Result<()> {
        if self.transform.is_none() {
            if !frame.keyframe {
                return Ok(());
            }
            self.transform = Some(self.open()?);
        }
        self.annexb.clear();
        if frame.keyframe {
            for set in [frame.sps, frame.pps] {
                self.annexb.extend_from_slice(&[0, 0, 0, 1]);
                self.annexb.extend_from_slice(set);
            }
        }
        let mut rest = frame.avcc;
        while rest.len() > 4 {
            let len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let end = (4 + len).min(rest.len());
            if !matches!(rest[4] & 31, 7 | 8) {
                self.annexb.extend_from_slice(&[0, 0, 0, 1]);
                self.annexb.extend_from_slice(&rest[4..end]);
            }
            rest = &rest[end..];
        }
        self.ticks += 166_667;
        // SAFETY: bufferen har mindst annexb.len() byte, og længden sættes til det skrevne.
        unsafe {
            let buffer = MFCreateMemoryBuffer(self.annexb.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(self.annexb.as_ptr(), data, self.annexb.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(self.annexb.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.ticks)?;
            sample.SetSampleDuration(166_667)?;
            let t = self.transform.clone().unwrap();
            if let Err(e) = t.ProcessInput(0, &sample, 0) {
                if e.code() != MF_E_NOTACCEPTING {
                    return Err(e);
                }
                self.drain(video, &t)?;
                t.ProcessInput(0, &sample, 0)?;
            }
            self.drain(video, &t)
        }
    }

    unsafe fn drain(&mut self, video: &Video, t: &IMFTransform) -> Result<()> {
        loop {
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            // SAFETY: dekoderen leverer selv billedet i D3D-tilstand; begge felter frigives herunder.
            let (result, sample) = unsafe {
                let result = t.ProcessOutput(0, &mut out, &mut status);
                let [mut b] = out;
                let sample = ManuallyDrop::take(&mut b.pSample);
                drop(ManuallyDrop::take(&mut b.pEvents));
                (result, sample)
            };
            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        self.show(video, &sample)?;
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => Self::choose_output(t)?,
                Err(e) => return Err(e),
            }
        }
    }

    fn show(&mut self, video: &Video, sample: &IMFSample) -> Result<()> {
        // SAFETY: teksturen hentes fra dekoderens eget billede og bruges, mens det holdes i live.
        let (texture, slice, desc) = unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut raw = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let texture = ID3D11Texture2D::from_raw(raw);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            (texture, buffer.GetSubresourceIndex()?, desc)
        };
        let (width, height, full) = self.info;
        let size = (width.min(desc.Width), height.min(desc.Height));
        let source = (desc.Width, desc.Height);
        if self.processor.as_ref().is_none_or(|p| (p.size, p.source, p.full_range) != (size, source, full)) {
            self.processor = Some(Processor::new(video, size, source, full)?);
        }
        let processor = self.processor.as_ref().unwrap();
        video.publish(size.0, size.1, |target| processor.blit(&texture, slice, target))
    }
}
