#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handshake {
    pub protocol: u16,
    pub build: u64,
    pub features: u64,
    pub max_message_bytes: u32,
    pub max_in_flight: u32,
    pub max_in_flight_bytes: u64,
    pub shared_memory: bool,
    pub pixel_formats: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NegotiationError {
    VersionMismatch,
    ResourceLimit,
}

impl Handshake {
    pub const SESSIONS: u64 = 1;
    pub const BLANK_DOCUMENTS: u64 = 1 << 1;
    pub const TAKEOVER: u64 = 1 << 2;
    pub const DOCUMENT_EDITS: u64 = 1 << 3;
    pub const BATCH: u64 = 1 << 4;
    pub const RECONNECT: u64 = 1 << 5;
    pub const RESOURCES: u64 = 1 << 6;
    pub const FRAMES: u64 = 1 << 7;
    pub const EVENTS: u64 = 1 << 8;
    pub const PLAYBACK: u64 = 1 << 9;
    pub const GRANTED_FILES: u64 = 1 << 10;
    pub const KEPT_DOCUMENTS: u64 = 1 << 11;

    /// Premultiplied sRGB, eight bits per channel in R, G, B, A order.
    pub const RGBA8: u32 = 1;

    pub fn negotiate(self, peer: Self) -> Result<Self, NegotiationError> {
        if self.protocol != peer.protocol || self.build != peer.build {
            return Err(NegotiationError::VersionMismatch);
        }
        let max_in_flight_bytes = self.max_in_flight_bytes.min(peer.max_in_flight_bytes);
        let max_in_flight = self.max_in_flight.min(peer.max_in_flight);
        let max_message_bytes = u64::from(self.max_message_bytes.min(peer.max_message_bytes))
            .min(max_in_flight_bytes) as u32;
        if max_message_bytes == 0 || max_in_flight == 0 {
            return Err(NegotiationError::ResourceLimit);
        }
        Ok(Self {
            features: self.features & peer.features,
            shared_memory: self.shared_memory && peer.shared_memory,
            pixel_formats: self.pixel_formats & peer.pixel_formats,
            max_message_bytes,
            max_in_flight,
            max_in_flight_bytes,
            ..self
        })
    }
}
