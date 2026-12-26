use super::{Inbox, Negotiation, Result, has_modifier, serialize, video_format};
use mesh_core_render::gpu::{
    DRM_FORMAT_ABGR8888, DmabufPlane, DmabufPlanes,
    capture::{ImportedFrame, TimelinePoints},
};
use pipewire::{self as pw, spa};
use spa::{
    param::{
        ParamType,
        format::FormatProperties,
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{ChoiceValue, Property, PropertyFlags, Value},
    sys,
    utils::{Choice, ChoiceEnum, ChoiceFlags, SpaTypes},
};
use std::os::fd::{FromRawFd, OwnedFd};
use std::ptr::NonNull;

const MAX_DIM: u32 = 1440;

pub(super) fn format(modifier: u64) -> Result<Vec<u8>> {
    // Wayland compositor RGBA pixels are premultiplied. SPA raw video has
    // no separate alpha-mode property to negotiate.
    let mut object = video_format(
        spa::pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::RGBA),
        MAX_DIM,
    );
    // The producer must get a chance to allocate and fixate even when the
    // consumer accepts exactly one modifier (PipeWire's DMA-BUF contract).
    object.properties.push(Property {
        key: FormatProperties::VideoModifier.as_raw(),
        flags: PropertyFlags::MANDATORY
            | PropertyFlags::from_bits_retain(sys::SPA_POD_PROP_FLAG_DONT_FIXATE),
        value: Value::Choice(ChoiceValue::Long(Choice(
            ChoiceFlags::empty(),
            ChoiceEnum::Enum {
                default: modifier as i64,
                alternatives: vec![modifier as i64],
            },
        ))),
    });
    serialize(object)
}

pub(super) fn supported(info: VideoInfoRaw, modifier: Option<u64>) -> bool {
    has_modifier(info)
        && info.flags().bits() & sys::SPA_VIDEO_FLAG_MODIFIER_FIXATION_REQUIRED == 0
        && Some(info.modifier()) == modifier
        && info.format() == VideoFormat::RGBA
        && (1..=MAX_DIM).contains(&info.size().width)
        && (1..=MAX_DIM).contains(&info.size().height)
}

pub(super) fn buffers(_state: &Negotiation) -> Result<Vec<Vec<u8>>> {
    let mut params = Vec::new();
    let range = |default, min, max| {
        Value::Choice(ChoiceValue::Int(Choice(
            ChoiceFlags::empty(),
            ChoiceEnum::Range { default, min, max },
        )))
    };
    let layout = |sync_fds| {
        spa::pod::object!(
            SpaTypes::ObjectParamBuffers,
            ParamType::Buffers,
            Property::new(sys::SPA_PARAM_BUFFERS_buffers, range(3, 1, 8)),
            Property::new(
                sys::SPA_PARAM_BUFFERS_blocks,
                range(1 + sync_fds, 1 + sync_fds, 4 + sync_fds)
            ),
            Property::new(
                sys::SPA_PARAM_BUFFERS_dataType,
                Value::Int(1 << sys::SPA_DATA_DmaBuf)
            ),
        )
    };
    #[cfg(mesh_spa_sync_timeline)]
    if _state.timelines {
        let mut explicit = layout(2);
        explicit.properties.push(Property {
            key: sys::SPA_PARAM_BUFFERS_metaType,
            flags: PropertyFlags::MANDATORY,
            value: Value::Int(1 << sys::SPA_META_SyncTimeline),
        });
        params.push(serialize(spa::pod::object!(
            SpaTypes::ObjectParamMeta,
            ParamType::Meta,
            Property::new(
                sys::SPA_PARAM_META_type,
                Value::Id(spa::utils::Id(sys::SPA_META_SyncTimeline))
            ),
            Property::new(
                sys::SPA_PARAM_META_size,
                Value::Int(size_of::<sys::spa_meta_sync_timeline>() as i32)
            ),
            Property::new(
                sys::SPA_PARAM_META_features,
                Value::Int(sys::SPA_META_FEATURE_SYNC_TIMELINE_RELEASE as i32)
            ),
        ))?);
        params.push(serialize(explicit)?);
    }
    params.push(serialize(layout(0))?);
    Ok(params)
}

// The safe PipeWire Buffer wrapper exposes only shared references to metadata.
// The consumer needs exclusive access to acknowledge a scheduled release.
struct Lease<'a> {
    stream: &'a pw::stream::Stream,
    buffer: NonNull<pw::sys::pw_buffer>,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        // SAFETY: this stream dequeued the buffer, which is returned once.
        unsafe { self.stream.queue_raw_buffer(self.buffer.as_ptr()) };
    }
}

pub(super) fn process(
    stream: &pw::stream::Stream,
    info: VideoInfoRaw,
    inbox: &Inbox,
) -> Result<Option<ImportedFrame>> {
    // SAFETY: null means no frame. Lease owns the dequeued buffer until
    // synchronous import has finished in this non-realtime callback.
    let Some(buffer) = NonNull::new(unsafe { stream.dequeue_raw_buffer() }) else {
        return Ok(None);
    };
    let lease = Lease { stream, buffer };
    let importer = inbox.importer.as_ref().ok_or("gpu_unavailable")?;
    // SAFETY: the live lease guarantees exclusive access to the SPA buffer,
    // its data entries and metadata until import returns.
    unsafe {
        let buffer = lease
            .buffer
            .as_ref()
            .buffer
            .as_mut()
            .ok_or("invalid_frame")?;
        import(buffer, info.modifier(), |planes, sync| {
            match importer.import(info.size().width, info.size().height, planes, sync) {
                Ok(image) => Ok(Some(image)),
                Err(mesh_core_render::gpu::GpuError::DmabufPending) => Ok(None),
                Err(_) => Err("gpu_import_failed"),
            }
        })
    }
}

fn duplicate(data: &sys::spa_data) -> Result<OwnedFd> {
    let fd = i32::try_from(data.fd).map_err(|_| "invalid_fd")?;
    // SAFETY: F_DUPFD_CLOEXEC checks the descriptor and returns a fresh fd.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        return Err("invalid_fd");
    }
    // SAFETY: ownership of the new descriptor transfers to the importer.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

/// The caller must exclusively hold the buffer and its SPA-owned arrays,
/// chunks, metadata and file descriptors for the duration of the call.
unsafe fn import<T>(
    buffer: &mut sys::spa_buffer,
    modifier: u64,
    consume: impl FnOnce(DmabufPlanes, Option<TimelinePoints>) -> Result<Option<T>>,
) -> Result<Option<T>> {
    if buffer.datas.is_null()
        || !(1..=6).contains(&buffer.n_datas)
        || (buffer.n_metas != 0 && buffer.metas.is_null())
    {
        return Err("invalid_frame");
    }
    // SAFETY: SPA supplies n_datas entries for the lifetime of the lease.
    let data = unsafe { std::slice::from_raw_parts(buffer.datas, buffer.n_datas as usize) };
    let count = data
        .iter()
        .take_while(|d| d.type_ == sys::SPA_DATA_DmaBuf)
        .count();
    if !(1..=4).contains(&count) {
        return Err("unsupported_planes");
    }
    let mut planes = Vec::with_capacity(count);
    for plane in &data[..count] {
        // SAFETY: a non-null chunk is owned by the leased buffer.
        let chunk = unsafe { plane.chunk.as_ref() }.ok_or("invalid_frame")?;
        if chunk.flags as u32 & (sys::SPA_CHUNK_FLAG_CORRUPTED | sys::SPA_CHUNK_FLAG_EMPTY) != 0 {
            return Ok(None);
        }
        if chunk.stride <= 0 {
            return Err("invalid_stride");
        }
        planes.push(DmabufPlane {
            fd: duplicate(plane)?,
            offset: plane
                .mapoffset
                .checked_add(chunk.offset)
                .ok_or("invalid_offset")?,
            stride: chunk.stride as u32,
        });
    }
    let input = DmabufPlanes {
        fourcc: DRM_FORMAT_ABGR8888,
        modifier,
        planes,
    };
    #[cfg(mesh_spa_sync_timeline)]
    {
        // SAFETY: the metadata array is valid under the lease. A partial
        // timeline must never be treated as an implicitly synchronized frame.
        let meta =
            unsafe { sys::spa_buffer_find_meta(buffer, sys::SPA_META_SyncTimeline).as_ref() };
        if let Some(meta) = meta {
            let [acquire, release] = &data[count..] else {
                return Err("missing_sync_fds");
            };
            if acquire.type_ != sys::SPA_DATA_SyncObj
                || release.type_ != sys::SPA_DATA_SyncObj
                || meta.size < size_of::<sys::spa_meta_sync_timeline>() as u32
                || meta.data.is_null()
            {
                return Err("invalid_timeline");
            }
            let timeline = meta.data.cast::<sys::spa_meta_sync_timeline>();
            // SAFETY: SPA provides a payload of at least the checked size.
            let points = unsafe { timeline.read_unaligned() };
            let sync = TimelinePoints {
                acquire: duplicate(acquire)?,
                acquire_point: points.acquire_point,
                release: duplicate(release)?,
                release_point: points.release_point,
            };
            let Some(frame) = consume(input, Some(sync))? else {
                return Ok(None);
            };
            // SAFETY: the consumer holds the exclusive lease. A failed
            // import leaves the producer responsible for the release.
            unsafe {
                (&raw mut (*timeline).flags).write_unaligned(
                    points.flags & !sys::SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE,
                );
            }
            return Ok(Some(frame));
        }
    }
    if count != data.len() {
        return Err("unsupported_planes");
    }
    consume(input, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::capture::stream::params;
    use spa::utils::{Id, Rectangle};
    use std::{fs::File, os::fd::AsRawFd, ptr};

    #[test]
    fn fixed_modifier_precedes_shm_and_linear_is_not_shm() {
        let mut state = Negotiation {
            modifier: Some(0),
            ..Default::default()
        };
        let offers = state.offers().unwrap();
        let formats = params(&offers).unwrap();
        assert_eq!(formats.len(), 2);
        let key = Id(sys::SPA_FORMAT_VIDEO_modifier);
        let dma = formats[0].as_object().unwrap();
        let modifier = dma.find_prop(key).unwrap();
        assert_eq!(
            modifier.flags().bits(),
            sys::SPA_POD_PROP_FLAG_MANDATORY | sys::SPA_POD_PROP_FLAG_DONT_FIXATE
        );
        assert_eq!(
            dma.find_prop(Id(sys::SPA_FORMAT_VIDEO_format))
                .unwrap()
                .value()
                .get_id()
                .unwrap()
                .0,
            VideoFormat::RGBA.as_raw()
        );
        assert!(formats[1].as_object().unwrap().find_prop(key).is_none());
        let mut info = VideoInfoRaw::default();
        info.parse(formats[0]).unwrap();
        info.set_size(Rectangle {
            width: 1440,
            height: 900,
        });
        assert!(!supported(info, state.modifier));
        info.set_flags(spa::param::video::VideoFlags::from_bits_retain(
            sys::SPA_VIDEO_FLAG_MODIFIER,
        ));
        assert!(supported(info, state.modifier));
        assert!(!supported(info, Some(1)));
        info.set_size(Rectangle {
            width: 1441,
            height: 900,
        });
        assert!(!supported(info, state.modifier));
        state.modifier = None;
        assert_eq!(state.offers().unwrap(), offers[1..]);
        assert_eq!(buffers(&state).unwrap().len(), 1);
    }

    fn data(file: &File, chunk: *mut sys::spa_chunk) -> sys::spa_data {
        sys::spa_data {
            type_: sys::SPA_DATA_DmaBuf,
            flags: sys::SPA_DATA_FLAG_READABLE,
            fd: i64::from(file.as_raw_fd()),
            mapoffset: 4096,
            maxsize: 0,
            data: ptr::null_mut(),
            chunk,
        }
    }

    fn buffer(data: &mut [sys::spa_data]) -> sys::spa_buffer {
        sys::spa_buffer {
            n_metas: 0,
            n_datas: data.len() as u32,
            metas: ptr::null_mut(),
            datas: data.as_mut_ptr(),
        }
    }

    #[test]
    fn duplicates_planes_without_mapping_and_rejects_bad_layouts() {
        let file = File::open("/dev/null").unwrap();
        let mut chunk = sys::spa_chunk {
            offset: 64,
            size: 0,
            stride: 320,
            flags: 0,
        };
        let mut planes = [data(&file, &mut chunk); 2];
        let mut frame = buffer(&mut planes);
        // SAFETY: all arrays and descriptors live throughout these calls.
        unsafe {
            let result = import(&mut frame, 17, |input, sync| {
                assert!(sync.is_none());
                assert_eq!(input.planes.len(), 2);
                assert_eq!(input.modifier, 17);
                assert_eq!(input.fourcc, DRM_FORMAT_ABGR8888);
                assert_eq!(input.planes[1].offset, 4160);
                assert_eq!(input.planes[1].stride, 320);
                assert_ne!(input.planes[1].fd.as_raw_fd(), file.as_raw_fd());
                Ok(Some(()))
            });
            assert_eq!(result, Ok(Some(())));
            let reject =
                |_, _| -> Result<Option<()>> { panic!("invalid frame must not be imported") };
            planes[1].type_ = sys::SPA_DATA_MemFd;
            assert!(import(&mut frame, 17, reject).is_err());
            planes[1].type_ = sys::SPA_DATA_DmaBuf;
            planes[1].fd = -1;
            assert!(import(&mut frame, 17, reject).is_err());
            planes[1].fd = i64::from(file.as_raw_fd());
            (*planes[0].chunk).flags = sys::SPA_CHUNK_FLAG_CORRUPTED as i32;
            assert_eq!(import(&mut buffer(&mut planes), 17, reject), Ok(None));
            (*planes[0].chunk).flags = 0;
            (*planes[0].chunk).stride = -1;
            assert!(import(&mut buffer(&mut planes), 17, reject).is_err());
        }
    }

    #[cfg(mesh_spa_sync_timeline)]
    #[test]
    fn timeline_release_is_acknowledged_only_after_successful_import() {
        let offers = buffers(&Negotiation {
            timelines: true,
            ..Default::default()
        })
        .unwrap();
        let layouts = params(&offers).unwrap();
        assert_eq!(layouts.len(), 3);
        let meta = layouts[0].as_object().unwrap();
        assert_eq!(
            meta.find_prop(Id(sys::SPA_PARAM_META_features))
                .unwrap()
                .value()
                .get_int()
                .unwrap(),
            sys::SPA_META_FEATURE_SYNC_TIMELINE_RELEASE as i32
        );
        let file = File::open("/dev/null").unwrap();
        let mut chunk = sys::spa_chunk {
            offset: 0,
            size: 0,
            stride: 320,
            flags: 0,
        };
        let mut sync = data(&file, ptr::null_mut());
        sync.type_ = sys::SPA_DATA_SyncObj;
        let mut planes = [data(&file, &mut chunk), sync, sync];
        let mut frame = buffer(&mut planes);
        let flag = sys::SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE;
        let mut timeline = sys::spa_meta_sync_timeline {
            flags: flag | 0x80,
            padding: 0,
            acquire_point: 71,
            release_point: 72,
        };
        let mut meta = sys::spa_meta {
            type_: sys::SPA_META_SyncTimeline,
            size: size_of_val(&timeline) as u32,
            data: (&raw mut timeline).cast(),
        };
        frame.n_metas = 1;
        frame.metas = &raw mut meta;
        // SAFETY: the unique metadata, arrays and fds are live until all calls return.
        unsafe {
            let reject = |_, _| -> Result<Option<()>> { panic!("missing sync fds") };
            frame.n_datas = 1;
            assert!(import(&mut frame, 0, reject).is_err());
            frame.n_datas = 3;
            assert_eq!(
                import(&mut frame, 0, |_, _| Err::<Option<()>, _>("failed")),
                Err("failed")
            );
            assert_eq!(timeline.flags, flag | 0x80);
            assert_eq!(import(&mut frame, 0, |_, _| Ok(None::<()>)), Ok(None));
            assert_eq!(timeline.flags, flag | 0x80);
            assert_eq!(
                import(&mut frame, 0, |input, sync| {
                    assert_eq!(input.planes.len(), 1);
                    let points = sync.unwrap();
                    assert_eq!((points.acquire_point, points.release_point), (71, 72));
                    Ok(Some(()))
                }),
                Ok(Some(()))
            );
            assert_eq!(timeline.flags, 0x80);
        }
    }
}
