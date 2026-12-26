use super::{Inbox, Pixels};
use pipewire::{self as pw, properties::properties, spa};
use spa::{
    buffer::{ChunkFlags, DataType},
    param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{Pod, Property, Value, serialize::PodSerializer},
    support::system::IoFlags,
    utils::{Fraction, Rectangle, SpaTypes},
};
use std::cell::Cell;
use std::os::{fd::OwnedFd, unix::net::UnixStream};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "gpu")]
mod dma;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Target {
    Node(u32),
    Serial(u64),
}

const MAX_DIM: u32 = 8192;
type Result<T> = std::result::Result<T, &'static str>;

fn serialize(object: spa::pod::Object) -> Result<Vec<u8>> {
    PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(object))
        .map(|pair| pair.0.into_inner())
        .map_err(|_| "negotiation_failed")
}

fn formats() -> Result<Vec<u8>> {
    serialize(video_format(
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
            VideoFormat::RGB,
            VideoFormat::BGR
        ),
        MAX_DIM,
    ))
}

fn video_format(format: Property, max_dim: u32) -> spa::pod::Object {
    spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        format,
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1280,
                height: 720
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: max_dim,
                height: max_dim
            }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 30, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 240, denom: 1 }
        ),
    )
}

fn buffers() -> Result<Vec<u8>> {
    serialize(spa::pod::object!(
        SpaTypes::ObjectParamBuffers,
        ParamType::Buffers,
        Property::new(
            spa::sys::SPA_PARAM_BUFFERS_dataType,
            Value::Int((1 << DataType::MemFd.as_raw()) | (1 << DataType::MemPtr.as_raw()))
        ),
    ))
}

fn params(bytes: &[Vec<u8>]) -> Result<Vec<&Pod>> {
    bytes
        .iter()
        .map(|bytes| Pod::from_bytes(bytes).ok_or("negotiation_failed"))
        .collect()
}

#[derive(Default)]
struct Negotiation {
    info: Option<VideoInfoRaw>,
    #[cfg(feature = "gpu")]
    modifier: Option<u64>,
    #[cfg(all(feature = "gpu", mesh_spa_sync_timeline))]
    timelines: bool,
}

impl Negotiation {
    fn offers(&self) -> Result<Vec<Vec<u8>>> {
        let mut offers = Vec::new();
        #[cfg(feature = "gpu")]
        if let Some(modifier) = self.modifier {
            offers.push(dma::format(modifier)?);
        }
        offers.push(formats()?);
        Ok(offers)
    }

    fn select(&mut self, stream: &pw::stream::Stream, pod: Option<&Pod>) -> Result<()> {
        self.info = None;
        let Some(pod) = pod else { return Ok(()) };
        let mut raw = VideoInfoRaw::default();
        raw.parse(pod).map_err(|_| "unsupported_format")?;
        if has_modifier(raw) {
            #[cfg(feature = "gpu")]
            {
                if !dma::supported(raw, self.modifier)
                    || stream
                        .update_params(&mut params(&dma::buffers(self)?)?)
                        .is_err()
                {
                    return self.fallback(stream);
                }
            }
            #[cfg(not(feature = "gpu"))]
            return Err("unsupported_format");
        } else {
            if !supported(raw) {
                return Err("unsupported_format");
            }
            stream
                .update_params(&mut params(&[buffers()?])?)
                .map_err(|_| "negotiation_failed")?;
        }
        self.info = Some(raw);
        Ok(())
    }

    #[cfg(feature = "gpu")]
    fn fallback(&mut self, stream: &pw::stream::Stream) -> Result<()> {
        self.info = None;
        self.modifier.take().ok_or("unsupported_format")?;
        stream
            .update_params(&mut params(&[formats()?, buffers()?])?)
            .map_err(|_| "negotiation_failed")
    }
}

fn has_modifier(raw: VideoInfoRaw) -> bool {
    raw.flags().bits() & spa::sys::SPA_VIDEO_FLAG_MODIFIER != 0
}

pub(super) fn run(fd: OwnedFd, target: Target, inbox: Arc<Inbox>, stop: UnixStream) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|_| "stream_failed")?;
    let weak = mainloop.downgrade();
    let _stop =
        mainloop
            .loop_()
            .add_io(stop, IoFlags::IN | IoFlags::HUP | IoFlags::ERR, move |_| {
                if let Some(mainloop) = weak.upgrade() {
                    mainloop.quit();
                }
            });
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|_| "stream_failed")?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|_| "remote_unavailable")?;
    let failure = Rc::new(Cell::new(None));
    let fail = {
        let failure = failure.clone();
        let weak = Rc::new(mainloop.downgrade());
        move |reason| {
            failure.set(Some(reason));
            if let Some(mainloop) = weak.upgrade() {
                mainloop.quit();
            }
        }
    };
    let failed = fail.clone();
    let _core = core
        .add_listener_local()
        .error(move |_, _, _, _| failed("remote_error"))
        .register();
    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Video",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
        "node.dont-reconnect" => "true",
    };
    let node = match target {
        Target::Serial(id) => {
            props.insert("target.object", id.to_string());
            None
        }
        Target::Node(id) => Some(id),
    };
    let stream = pw::stream::StreamBox::new(&core, "MESH window preview", props)
        .map_err(|_| "stream_failed")?;
    let first = Rc::new(Cell::new(false));
    let ready = first.clone();
    let timeout = fail.clone();
    let timer = mainloop.loop_().add_timer(move |_| {
        if !ready.get() {
            timeout("stream_timeout");
        }
    });
    timer.update_timer(Some(Duration::from_secs(12)), None);
    let negotiation = Negotiation {
        info: None,
        #[cfg(feature = "gpu")]
        modifier: inbox.importer.as_ref().map(|importer| importer.modifier()),
        #[cfg(all(feature = "gpu", mesh_spa_sync_timeline))]
        timelines: inbox
            .importer
            .as_ref()
            .is_some_and(|importer| importer.supports_timelines()),
    };
    let offers = negotiation.offers()?;
    let state_error = fail.clone();
    let format_error = fail.clone();
    let _listener = stream
        .add_local_listener_with_user_data(negotiation)
        .state_changed(move |_, _, _, state| match state {
            pw::stream::StreamState::Error(_) => state_error("stream_failed"),
            pw::stream::StreamState::Unconnected => state_error("closed"),
            _ => {}
        })
        .param_changed(move |stream, state, id, pod| {
            if id == ParamType::Format.as_raw()
                && let Err(error) = state.select(stream, pod)
            {
                format_error(error);
            }
        })
        .process(move |stream, state| {
            #[cfg(feature = "gpu")]
            if let Some(info) = state.info.filter(|info| has_modifier(*info)) {
                match dma::process(stream, info, &inbox) {
                    Ok(Some(frame)) => {
                        first.set(true);
                        inbox.send_gpu(frame);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        if let Err(error) = state.fallback(stream) {
                            fail(error);
                        }
                    }
                }
                return;
            }
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(info) = state.info else { return };
            let [plane] = buffer.datas_mut() else {
                return fail("unsupported_planes");
            };
            if !matches!(plane.type_(), DataType::MemFd | DataType::MemPtr)
                || plane.as_raw().chunk.is_null()
            {
                return fail("unsupported_memory");
            }
            let chunk = plane.chunk();
            if chunk.flags().contains(ChunkFlags::CORRUPTED) || chunk.size() == 0 {
                return;
            }
            let (offset, size, stride) = (chunk.offset(), chunk.size(), chunk.stride());
            let Some(data) = plane.data() else {
                return fail("unmapped_frame");
            };
            match unpack(info, data, offset, size, stride) {
                Some(pixels) => {
                    first.set(true);
                    inbox.send(Ok(pixels));
                }
                None => fail("invalid_frame"),
            }
        })
        .register()
        .map_err(|_| "stream_failed")?;
    stream
        .connect(
            spa::utils::Direction::Input,
            node,
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params(&offers)?,
        )
        .map_err(|_| "negotiation_failed")?;
    mainloop.run();
    failure.get().map_or(Ok(()), Err)
}

fn supported(info: VideoInfoRaw) -> bool {
    matches!(
        info.format(),
        VideoFormat::BGRx
            | VideoFormat::BGRA
            | VideoFormat::RGBx
            | VideoFormat::RGBA
            | VideoFormat::RGB
            | VideoFormat::BGR
    ) && (1..=MAX_DIM).contains(&info.size().width)
        && (1..=MAX_DIM).contains(&info.size().height)
}

fn unpack(info: VideoInfoRaw, bytes: &[u8], offset: u32, size: u32, stride: i32) -> Option<Pixels> {
    if !supported(info) {
        return None;
    }
    let stride = usize::try_from(stride).ok()?;
    let offset = offset as usize;
    let chunk = bytes.get(offset..offset.checked_add(size as usize)?)?;
    let Rectangle { width, height } = info.size();
    let bytes_per_pixel = match info.format() {
        VideoFormat::RGB | VideoFormat::BGR => 3,
        _ => 4,
    };
    let row = width as usize * bytes_per_pixel;
    if stride < row || stride.checked_mul(height as usize - 1)?.checked_add(row)? > chunk.len() {
        return None;
    }
    // Decimate large windows before allocating the channel's bounded RGBA
    // image. Neither padding nor bytes outside the declared chunk are pixels.
    let step = width.max(height).div_ceil(1440) as usize;
    let (w, h) = (width.div_ceil(step as u32), height.div_ceil(step as u32));
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    let bgr = matches!(
        info.format(),
        VideoFormat::BGRx | VideoFormat::BGRA | VideoFormat::BGR
    );
    let alpha = matches!(info.format(), VideoFormat::RGBA | VideoFormat::BGRA);
    for y in (0..height as usize).step_by(step) {
        let start = y * stride;
        for pixel in chunk[start..start + row]
            .chunks_exact(bytes_per_pixel)
            .step_by(step)
        {
            let (r, b) = if bgr {
                (pixel[2], pixel[0])
            } else {
                (pixel[0], pixel[2])
            };
            rgba.extend_from_slice(&[r, pixel[1], b, if alpha { pixel[3] } else { 255 }]);
        }
    }
    Some(Pixels {
        width: w,
        height: h,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(format: VideoFormat, width: u32, height: u32) -> VideoInfoRaw {
        let mut info = VideoInfoRaw::new();
        info.set_format(format);
        info.set_size(Rectangle { width, height });
        info
    }

    #[test]
    fn packed_formats_skip_padding_and_honor_offset_and_alpha() {
        let bytes = [111, 111, 1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8, 123];
        for (format, expected) in [
            (VideoFormat::BGRA, [3, 2, 1, 4, 7, 6, 5, 8]),
            (VideoFormat::BGRx, [3, 2, 1, 255, 7, 6, 5, 255]),
            (VideoFormat::RGBx, [1, 2, 3, 255, 5, 6, 7, 255]),
            (VideoFormat::RGBA, [1, 2, 3, 4, 5, 6, 7, 8]),
        ] {
            let frame = unpack(info(format, 1, 2), &bytes, 2, 12, 8).unwrap();
            assert_eq!(frame.rgba, expected);
        }
    }

    #[test]
    fn three_byte_pixels_do_not_consume_padding_or_next_pixel() {
        let bytes = [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12];
        let frame = unpack(info(VideoFormat::BGR, 2, 2), &bytes, 0, 14, 8).unwrap();
        assert_eq!(
            frame.rgba,
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
        assert!(unpack(info(VideoFormat::RGB, 2, 2), &bytes, 0, 13, 8).is_none());
    }

    #[test]
    fn invalid_memory_layouts_do_not_publish() {
        for (offset, size, stride) in [
            (0, 7, 4),
            (1, 8, 4),
            (0, 8, -4),
            (0, 8, 3),
            (0, 8, i32::MAX),
            (u32::MAX, 8, 4),
        ] {
            assert!(unpack(info(VideoFormat::BGRA, 1, 2), &[0; 8], offset, size, stride).is_none());
        }
        for desc in [
            info(VideoFormat::I420, 1, 1),
            info(VideoFormat::BGRA, 0, 1),
            info(VideoFormat::BGRA, 1, MAX_DIM + 1),
        ] {
            assert!(unpack(desc, &[0; 8], 0, 8, 4).is_none());
        }
        let pixels = unpack(info(VideoFormat::BGRx, 1441, 1), &[0; 5764], 0, 5764, 5764).unwrap();
        assert_eq!((pixels.width, pixels.height), (721, 1));
        assert!(pixels.rgba.len() <= 8 * 1024 * 1024);
    }

    #[test]
    fn negotiation_pods_are_well_formed() {
        let bytes = formats().unwrap();
        let fmt = Pod::from_bytes(&bytes).unwrap();
        assert_eq!(
            spa::param::format_utils::parse_format(fmt).unwrap(),
            (MediaType::Video, MediaSubtype::Raw)
        );
        assert!(Pod::from_bytes(&buffers().unwrap()).is_some());
    }
}

#[cfg(test)]
mod private_server;
