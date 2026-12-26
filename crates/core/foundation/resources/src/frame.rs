use crate::{ResourceByteBudget, ResourceByteReservation};
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

pub const FRAME_SCHEME: &str = "mesh-frame:";
const HANDLE_HEX_LEN: usize = 32;
const MAX_FRAME_DIMENSION: u32 = 4096;
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_OWNER_BYTES: usize = 32 * 1024 * 1024;
const MAX_FRAME_BYTES_TOTAL: usize = 128 * 1024 * 1024;
const MAX_OWNER_CHANNELS: usize = 8;

/// Whether the value has the syntax of a live frame handle.
pub fn is_frame_handle(value: &str) -> bool {
    value.strip_prefix(FRAME_SCHEME).is_some_and(|id| {
        id.len() == HANDLE_HEX_LEN
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Notification for one frame replacement or stream retirement.
pub trait FrameObserver: Send + Sync {
    fn frame_changed(&self);
}

enum FrameContent {
    Rgba(Vec<u8>),
    External(Box<dyn std::any::Any + Send + Sync>),
}

/// An immutable snapshot charged at four bytes per pixel.
pub struct LiveFrame {
    width: u32,
    height: u32,
    content: FrameContent,
    _owner_budget: ResourceByteReservation,
    _total_budget: ResourceByteReservation,
}

impl LiveFrame {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Tightly packed straight-alpha RGBA8, when backed by CPU pixels.
    pub fn rgba(&self) -> Option<&[u8]> {
        match &self.content {
            FrameContent::Rgba(bytes) => Some(bytes),
            FrameContent::External(_) => None,
        }
    }

    /// Access an immutable renderer-owned payload by its concrete type.
    pub fn external<T: 'static>(&self) -> Option<&T> {
        match &self.content {
            FrameContent::External(snapshot) => snapshot.downcast_ref(),
            FrameContent::Rgba(_) => None,
        }
    }
}

struct FrameSlot {
    audience: Option<Weak<dyn FrameObserver>>,
    latest: Arc<LiveFrame>,
    observers: Vec<Weak<dyn FrameObserver>>,
}

type FrameRegistry = HashMap<Arc<str>, FrameSlot>;

fn slots() -> MutexGuard<'static, FrameRegistry> {
    static SLOTS: OnceLock<Mutex<FrameRegistry>> = OnceLock::new();
    SLOTS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// Read the current frame and subscribe to the next change in one operation.
/// The subscription is weak and is consumed when the stream changes.
pub fn latest_frame(
    handle: &str,
    observer: Option<Weak<dyn FrameObserver>>,
) -> Option<Arc<LiveFrame>> {
    let mut slots = slots();
    let slot = slots.get_mut(handle)?;
    if let Some(audience) = &slot.audience
        && !observer
            .as_ref()
            .is_some_and(|consumer| consumer.strong_count() > 0 && consumer.ptr_eq(audience))
    {
        return None;
    }
    if let Some(observer) = observer {
        slot.observers.retain(|entry| entry.strong_count() > 0);
        if !slot.observers.iter().any(|entry| entry.ptr_eq(&observer)) {
            slot.observers.push(observer);
        }
    }
    Some(Arc::clone(&slot.latest))
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error(
        "frame channel names must contain 1 to 64 ASCII letters, digits, dashes, or underscores"
    )]
    InvalidName,
    #[error("external frames require a private paint consumer")]
    PrivateOnly,
    #[error("frame dimensions {0}x{1} must fit within 1..={MAX_FRAME_DIMENSION}")]
    InvalidSize(u32, u32),
    #[error("frame needs exactly {expected} RGBA8 bytes but has {actual}")]
    InvalidLength { expected: usize, actual: usize },
    #[error("frame exceeds the {MAX_FRAME_BYTES}-byte limit")]
    TooLarge,
    #[error("provider already owns {MAX_OWNER_CHANNELS} frame channels")]
    ChannelLimit,
    #[error("live frame storage budget exceeded")]
    Budget,
    #[error("could not allocate an opaque live frame handle")]
    Entropy,
    #[error("state references live frame '{0}', which this provider does not own")]
    Unregistered(String),
}

/// One producer generation's registered frame streams.
#[derive(Debug)]
pub struct FrameOwner {
    audience: Option<Weak<dyn FrameObserver>>,
    channels: Mutex<HashMap<String, Arc<str>>>,
    budget: ResourceByteBudget,
}

impl Default for FrameOwner {
    fn default() -> Self {
        Self {
            audience: None,
            channels: Mutex::default(),
            budget: ResourceByteBudget::new(MAX_OWNER_BYTES),
        }
    }
}

impl FrameOwner {
    /// Restrict every channel to the given paint consumer's lifetime and identity.
    pub fn for_consumer(audience: Weak<dyn FrameObserver>) -> Self {
        let mut owner = Self::default();
        owner.audience = Some(audience);
        owner
    }

    /// Publish one frame, replacing the previous frame of the named channel.
    /// The first publication creates its handle. A rejected frame leaves the
    /// previous contents and handle available.
    pub fn publish(
        &self,
        name: &str,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<Arc<str>, FrameError> {
        self.publish_content(name, width, height, FrameContent::Rgba(rgba))
    }

    /// Publish an immutable renderer snapshot to a private paint consumer.
    /// The same channel, dimension and byte limits apply as for CPU pixels.
    pub fn publish_external(
        &self,
        name: &str,
        width: u32,
        height: u32,
        snapshot: impl std::any::Any + Send + Sync,
    ) -> Result<Arc<str>, FrameError> {
        if self.audience.is_none() {
            return Err(FrameError::PrivateOnly);
        }
        self.publish_content(
            name,
            width,
            height,
            FrameContent::External(Box::new(snapshot)),
        )
    }

    fn publish_content(
        &self,
        name: &str,
        width: u32,
        height: u32,
        content: FrameContent,
    ) -> Result<Arc<str>, FrameError> {
        static TOTAL: OnceLock<ResourceByteBudget> = OnceLock::new();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        {
            return Err(FrameError::InvalidName);
        }
        if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION
        {
            return Err(FrameError::InvalidSize(width, height));
        }
        let expected = width as usize * height as usize * 4;
        if expected > MAX_FRAME_BYTES {
            return Err(FrameError::TooLarge);
        }
        if let FrameContent::Rgba(rgba) = &content
            && rgba.len() != expected
        {
            return Err(FrameError::InvalidLength {
                expected,
                actual: rgba.len(),
            });
        }
        let (handle, observers, previous) = {
            let mut channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let existing = channels.get(name).cloned();
            if existing.is_none() && channels.len() >= MAX_OWNER_CHANNELS {
                return Err(FrameError::ChannelLimit);
            }
            let latest = Arc::new(LiveFrame {
                width,
                height,
                content,
                _owner_budget: self
                    .budget
                    .try_reserve(expected)
                    .ok_or(FrameError::Budget)?,
                _total_budget: TOTAL
                    .get_or_init(|| ResourceByteBudget::new(MAX_FRAME_BYTES_TOTAL))
                    .try_reserve(expected)
                    .ok_or(FrameError::Budget)?,
            });
            let mut slots = slots();
            if let Some(handle) = existing {
                let slot = slots
                    .get_mut(&handle)
                    .expect("channel owns a registered slot");
                let previous = std::mem::replace(&mut slot.latest, latest);
                (handle, std::mem::take(&mut slot.observers), Some(previous))
            } else {
                let handle = new_handle()?;
                if slots.contains_key(&handle) {
                    return Err(FrameError::Entropy);
                }
                slots.insert(
                    Arc::clone(&handle),
                    FrameSlot {
                        audience: self.audience.clone(),
                        latest,
                        observers: Vec::new(),
                    },
                );
                channels.insert(name.to_string(), Arc::clone(&handle));
                (handle, Vec::new(), None)
            }
        };
        // Renderer resources can run destructors. Drop them outside both registry locks.
        drop(previous);
        notify(observers);
        Ok(handle)
    }

    /// Verify that every referenced live stream is owned by this producer.
    pub fn validate<'a>(
        &self,
        handles: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), FrameError> {
        let channels = self
            .channels
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for handle in handles {
            if !channels
                .values()
                .any(|registered| registered.as_ref() == handle)
            {
                return Err(FrameError::Unregistered(handle.into()));
            }
        }
        Ok(())
    }

    /// Retire a channel. The handle stops resolving immediately.
    pub fn close(&self, name: &str) -> bool {
        let slot = {
            let mut channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            channels
                .remove(name)
                .and_then(|handle| slots().remove(&handle))
        };
        if let Some(slot) = slot {
            notify(slot.observers);
            true
        } else {
            false
        }
    }

    /// Retire all channels when the producer stops.
    pub fn clear(&self) {
        let retired = {
            let mut channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let mut slots = slots();
            channels
                .drain()
                .filter_map(|(_, handle)| slots.remove(&handle))
                .collect::<Vec<_>>()
        };
        for slot in retired {
            notify(slot.observers);
        }
    }
}

impl Drop for FrameOwner {
    fn drop(&mut self) {
        self.clear();
    }
}

fn new_handle() -> Result<Arc<str>, FrameError> {
    let mut bytes = [0_u8; HANDLE_HEX_LEN / 2];
    getrandom::fill(&mut bytes).map_err(|_| FrameError::Entropy)?;
    let mut handle = String::with_capacity(FRAME_SCHEME.len() + HANDLE_HEX_LEN);
    handle.push_str(FRAME_SCHEME);
    for byte in bytes {
        write!(handle, "{byte:02x}").expect("formatting into a String cannot fail");
    }
    Ok(handle.into())
}

fn notify(observers: Vec<Weak<dyn FrameObserver>>) {
    for observer in observers
        .into_iter()
        .filter_map(|observer| observer.upgrade())
    {
        observer.frame_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_live_frame_publications_leave_the_latest_frame_intact() {
        let owner = FrameOwner::default();
        let pixels = vec![1, 2, 3, 255];
        let handle = owner.publish("test", 1, 1, pixels.clone()).unwrap();
        assert!(is_frame_handle(&handle));
        assert!(matches!(
            owner.publish("test", 0, 1, Vec::new()),
            Err(FrameError::InvalidSize(..))
        ));
        assert!(matches!(
            owner.publish("test", 1, 1, vec![0, 1, 2]),
            Err(FrameError::InvalidLength { .. })
        ));
        assert!(matches!(
            owner.publish("test", 4096, 4096, Vec::new()),
            Err(FrameError::TooLarge)
        ));
        assert_eq!(latest_frame(&handle, None).unwrap().rgba().unwrap(), pixels);

        let other = FrameOwner::default();
        assert!(other.validate([handle.as_ref()]).is_err());
        assert_ne!(other.publish("test", 1, 1, pixels.clone()).unwrap(), handle);
        assert!(owner.close("test"));
        assert_ne!(owner.publish("test", 1, 1, pixels).unwrap(), handle);
        assert!(latest_frame(&handle, None).is_none());
    }

    #[test]
    fn restricted_frames_require_the_same_live_consumer_on_every_read() {
        struct Consumer;
        impl FrameObserver for Consumer {
            fn frame_changed(&self) {}
        }
        let granted: Arc<dyn FrameObserver> = Arc::new(Consumer);
        let other: Arc<dyn FrameObserver> = Arc::new(Consumer);
        let subscriber = Arc::downgrade(&granted);
        let owner = FrameOwner::for_consumer(subscriber.clone());
        let handle = owner.publish("window", 1, 1, vec![1; 4]).unwrap();
        assert!(latest_frame(&handle, None).is_none());
        assert!(latest_frame(&handle, Some(Arc::downgrade(&other))).is_none());
        assert!(latest_frame(&handle, Some(subscriber.clone())).is_some());
        assert!(matches!(
            FrameOwner::default().publish_external("window", 1, 1, 42u32),
            Err(FrameError::PrivateOnly)
        ));
        assert!(matches!(
            owner.publish_external("window", 4096, 4096, 42u32),
            Err(FrameError::TooLarge)
        ));
        let external = owner.publish_external("window", 1, 1, 42u32).unwrap();
        assert_eq!(external, handle);
        let snapshot = latest_frame(&handle, Some(subscriber.clone())).unwrap();
        assert_eq!(snapshot.external::<u32>(), Some(&42));
        assert!(snapshot.rgba().is_none());
        assert!(latest_frame(&handle, Some(Arc::downgrade(&other))).is_none());
        owner.publish("window", 1, 1, vec![2; 4]).unwrap();
        assert!(latest_frame(&handle, Some(Arc::downgrade(&other))).is_none());
        drop(granted);
        assert!(latest_frame(&handle, Some(subscriber)).is_none());
    }

    #[test]
    fn live_frame_owner_bounds_distinct_channels() {
        let owner = FrameOwner::default();
        for index in 0..MAX_OWNER_CHANNELS {
            owner
                .publish(&format!("slot_{index}"), 1, 1, vec![0; 4])
                .unwrap();
        }
        assert!(matches!(
            owner.publish("overflow", 1, 1, vec![0; 4]),
            Err(FrameError::ChannelLimit)
        ));
        assert!(owner.publish("slot_0", 1, 1, vec![255; 4]).is_ok());
        assert!(owner.close("slot_0"));
        assert!(owner.publish("overflow", 1, 1, vec![0; 4]).is_ok());
    }
}
