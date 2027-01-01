use std::io::{self, Read, Write};

use eoc::Credential;

use crate::{Error, Handshake, MAX_ATOM_BYTES, MAX_ATOMS};

pub(super) const CONTROL_BYTES: usize = 54;
pub(super) const HELLO_BYTES: usize = CONTROL_BYTES + 39;
pub(super) const MAX_FRAME_BYTES: usize = CONTROL_BYTES + 12 + MAX_ATOMS * (2 + MAX_ATOM_BYTES);
pub(super) const CHUNK_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum Op {
    Start,
    Standby,
    Takeover,
    OpenSession,
    NewDocument,
    CloseDocument,
    CloseSession,
    Shutdown,
    Batch = 11,
    InsertAtom,
    Undo,
    Redo,
    Inspect,
    Restore,
    Resume,
    Outcome,
    Confirm,
    Cancel,
    Credit,
    Release,
    Chunk,
    Event,
    Sync,
    Share,
    Withdraw,
    OpenResource,
    AttachFont,
    Render,
    Export,
    Play,
    Media,
    SetLimits = 48,
    Quotas,
    OpenFile,
    SaveFile,
    #[cfg(feature = "isolation-probe")]
    Probe,
    FileStatus = 56,
    Encode,
    MarkSaved,
    Capture,
    Rebuild,
    CreateDocument = 64,
    Apply,
    Ask,
    /// Compute threads the whole process may use. Takes effect while a request runs.
    SetSlots,
}

/// Whose numbering a request follows, and whether a repeat may run again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Class {
    Greeting,
    /// At most once, numbered per process.
    Process,
    /// At most once, numbered per session.
    Session,
    /// Read only, numbered per process generation and never repeated.
    Query,
    /// One way.
    Notice,
}

/// The identity of one request. Its answer, cancellation and stream name the same lane.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct Lane {
    pub write: bool,
    pub session: u128,
    pub request: u64,
}

impl Op {
    pub(super) fn decode(value: u8) -> Result<Self, Error> {
        use Op::*;
        [
            Start,
            Standby,
            Takeover,
            OpenSession,
            NewDocument,
            CloseDocument,
            CloseSession,
            Shutdown,
            Batch,
            InsertAtom,
            Undo,
            Redo,
            Inspect,
            Restore,
            Resume,
            Outcome,
            Confirm,
            Cancel,
            Credit,
            Release,
            Chunk,
            Event,
            Sync,
            Share,
            Withdraw,
            OpenResource,
            AttachFont,
            Render,
            Export,
            Play,
            Media,
            SetLimits,
            Quotas,
            OpenFile,
            SaveFile,
            #[cfg(feature = "isolation-probe")]
            Probe,
            FileStatus,
            Encode,
            MarkSaved,
            Capture,
            Rebuild,
            CreateDocument,
            Apply,
            Ask,
            SetSlots,
        ]
        .into_iter()
        .find(|op| *op as u8 == value)
        .ok_or(Error::Corrupt)
    }

    pub(super) fn greeting(self) -> bool {
        self.class() == Class::Greeting
    }

    pub(super) fn class(self) -> Class {
        use Op::*;
        match self {
            Start | Standby | Batch | Resume => Class::Greeting,
            Takeover | OpenSession | CloseSession | Shutdown => Class::Process,
            NewDocument | CloseDocument | InsertAtom | Undo | Redo | Restore | OpenResource
            | AttachFont | Play | SetLimits | OpenFile | SaveFile | MarkSaved | Rebuild
            | CreateDocument | Apply => Class::Session,
            Inspect | Outcome | Sync | Share | Render | Export | Media | Quotas | FileStatus
            | Encode | Capture | Ask => Class::Query,
            #[cfg(feature = "isolation-probe")]
            Probe => Class::Query,
            Confirm | Cancel | Credit | Release | Chunk | Event | Withdraw | SetSlots => {
                Class::Notice
            }
        }
    }

    /// Requests of protocol 1 keep their bare refusals and empty bodies.
    fn carries(self) -> bool {
        use Op::*;
        !matches!(
            self,
            Start
                | Standby
                | Batch
                | Resume
                | Takeover
                | OpenSession
                | CloseSession
                | Shutdown
                | NewDocument
                | CloseDocument
                | Confirm
        )
    }

    pub(super) fn needs_document(self) -> bool {
        use Op::*;
        self.edits()
            || matches!(
                self,
                CloseDocument
                    | AttachFont
                    | Render
                    | Export
                    | Play
                    | Media
                    | Release
                    | FileStatus
                    | Encode
                    | MarkSaved
                    | Capture
                    | SaveFile
                    | Apply
                    | Ask
            )
    }

    pub(super) fn needs_session(self) -> bool {
        use Op::*;
        #[cfg(feature = "isolation-probe")]
        if self == Probe {
            return true;
        }
        self.needs_document()
            || matches!(
                self,
                CloseSession
                    | NewDocument
                    | OpenResource
                    | Sync
                    | Share
                    | Withdraw
                    | SetLimits
                    | Quotas
                    | OpenFile
                    | Rebuild
                    | CreateDocument
            )
    }

    pub(super) fn lengthy(self) -> bool {
        self.locates() || matches!(self, Self::Restore | Self::Shutdown)
    }

    /// Refusals of these requests name the place or the quota that caused them.
    pub(super) fn locates(self) -> bool {
        use Op::*;
        matches!(
            self,
            OpenResource
                | AttachFont
                | Render
                | Export
                | Play
                | Media
                | OpenFile
                | SaveFile
                | Encode
                | Capture
                | Rebuild
                | CreateDocument
                | Apply
                | Ask
        )
    }

    /// Work on document content, which runs under the limits of its session.
    pub(super) fn measured(self) -> bool {
        self.locates() || self.edits()
    }

    /// The payload may hold the credential of an encrypted document.
    pub(super) fn takes_credential(self) -> bool {
        matches!(self, Self::OpenFile | Self::OpenResource | Self::Rebuild)
    }

    /// The payload ends with one lent file.
    pub(super) fn takes_file(self) -> bool {
        matches!(self, Self::OpenFile | Self::SaveFile)
    }

    pub(super) fn edits(self) -> bool {
        matches!(
            self,
            Self::InsertAtom | Self::Undo | Self::Redo | Self::Inspect | Self::Restore
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum Status {
    Success,
    Unauthorized,
    VersionMismatch,
    ResourceLimit,
    Conflict,
    InvalidHandle,
    InternalError,
    Unsupported,
    Corrupt,
    StaleRevision = 11,
    PasswordRequired,
    InvalidPassword,
    ProtectionUnavailable,
    ReadOnly,
    CommitUnknown,
    CalculationFailed,
    LossySave,
    Cancelled,
    DeviceLost,
    IoError,
    NotIsolated = 32,
}

impl Status {
    pub(super) fn decode(value: u8) -> Result<Self, Error> {
        use Status::*;
        [
            Success,
            Unauthorized,
            VersionMismatch,
            ResourceLimit,
            Conflict,
            InvalidHandle,
            InternalError,
            Unsupported,
            Corrupt,
            StaleRevision,
            PasswordRequired,
            InvalidPassword,
            ProtectionUnavailable,
            ReadOnly,
            CommitUnknown,
            CalculationFailed,
            LossySave,
            Cancelled,
            DeviceLost,
            IoError,
            NotIsolated,
        ]
        .into_iter()
        .find(|status| *status as u8 == value)
        .ok_or(Error::Corrupt)
    }

    pub(super) fn of(error: &Error) -> Self {
        match error {
            Error::Io(_) | Error::Timeout => Self::IoError,
            Error::Random(_) | Error::InternalError | Error::Exit(_) => Self::InternalError,
            Error::Corrupt => Self::Corrupt,
            Error::VersionMismatch { .. } => Self::VersionMismatch,
            Error::Unauthorized => Self::Unauthorized,
            Error::InvalidHandle => Self::InvalidHandle,
            Error::Unsupported => Self::Unsupported,
            Error::StaleRevision => Self::StaleRevision,
            Error::CommitUnknown => Self::CommitUnknown,
            Error::Conflict | Error::InterfaceThread => Self::Conflict,
            Error::ResourceLimit => Self::ResourceLimit,
            Error::PasswordRequired => Self::PasswordRequired,
            Error::InvalidPassword => Self::InvalidPassword,
            Error::ProtectionUnavailable => Self::ProtectionUnavailable,
            Error::ReadOnly => Self::ReadOnly,
            Error::CalculationFailed => Self::CalculationFailed,
            Error::LossySave => Self::LossySave,
            Error::Cancelled => Self::Cancelled,
            Error::DeviceLost => Self::DeviceLost,
            Error::NotIsolated => Self::NotIsolated,
        }
    }

    pub(super) fn check(self) -> Result<(), Error> {
        Err(match self {
            Self::Success => return Ok(()),
            Self::Unauthorized => Error::Unauthorized,
            Self::ResourceLimit => Error::ResourceLimit,
            Self::Conflict => Error::Conflict,
            Self::InvalidHandle => Error::InvalidHandle,
            Self::InternalError => Error::InternalError,
            Self::Unsupported => Error::Unsupported,
            Self::StaleRevision => Error::StaleRevision,
            Self::PasswordRequired => Error::PasswordRequired,
            Self::InvalidPassword => Error::InvalidPassword,
            Self::ProtectionUnavailable => Error::ProtectionUnavailable,
            Self::ReadOnly => Error::ReadOnly,
            Self::CommitUnknown => Error::CommitUnknown,
            Self::CalculationFailed => Error::CalculationFailed,
            Self::LossySave => Error::LossySave,
            Self::Cancelled => Error::Cancelled,
            Self::DeviceLost => Error::DeviceLost,
            Self::NotIsolated => Error::NotIsolated,
            Self::IoError => Error::Io(io::ErrorKind::Other.into()),
            Self::Corrupt | Self::VersionMismatch => Error::Corrupt,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Frame {
    pub op: Op,
    pub status: Status,
    pub request: u64,
    pub generation: u128,
    pub session: u128,
    pub document: u64,
    pub hello: Option<Handshake>,
    pub payload: Vec<u8>,
}

pub(super) fn take<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    input.read_exact(&mut data)?;
    Ok(data)
}

impl Frame {
    pub(super) fn new(op: Op, request: u64, generation: u128) -> Self {
        Self {
            op,
            request,
            generation,
            session: 0,
            document: 0,
            status: Status::Success,
            hello: None,
            payload: Vec::new(),
        }
    }

    pub(super) fn lane(&self) -> Lane {
        let write = matches!(self.op.class(), Class::Process | Class::Session);
        Lane {
            write,
            session: if self.op.class() == Class::Process {
                0
            } else {
                self.session
            },
            request: self.request,
        }
    }

    /// Clears a credential from memory once the frame has served its purpose.
    pub(super) fn scrub(&mut self) {
        if self.op.takes_credential() {
            drop(Credential::new(std::mem::take(&mut self.payload)));
        }
    }

    pub(super) fn size(&self) -> usize {
        CONTROL_BYTES + self.payload.len()
    }

    fn check_size(&self, size: usize) -> Result<(), Error> {
        let body = (8..=MAX_FRAME_BYTES - CONTROL_BYTES).contains(&size);
        let valid = if self.op.edits() && self.status == Status::Success {
            body
        } else {
            size == 0 || (body && self.op.carries() && !self.op.edits())
        };
        valid.then_some(()).ok_or(Error::Corrupt)
    }

    pub(super) fn write(&self, output: &mut impl Write) -> Result<(), Error> {
        if self.op.greeting() != self.hello.is_some() {
            return Err(Error::Corrupt);
        }
        self.check_size(self.payload.len())?;
        let header = if self.hello.is_some() {
            HELLO_BYTES
        } else {
            CONTROL_BYTES
        };
        let mut bytes = [0; HELLO_BYTES];
        let len = header + self.payload.len();
        let mut data = &mut bytes[..header];
        data.write_all(&((len - 4) as u32).to_le_bytes())?;
        data.write_all(&[self.op as u8, self.status as u8])?;
        data.write_all(&self.request.to_le_bytes())?;
        data.write_all(&self.generation.to_le_bytes())?;
        data.write_all(&self.session.to_le_bytes())?;
        data.write_all(&self.document.to_le_bytes())?;
        if let Some(h) = self.hello {
            data.write_all(&h.protocol.to_le_bytes())?;
            data.write_all(&h.build.to_le_bytes())?;
            data.write_all(&h.features.to_le_bytes())?;
            data.write_all(&h.max_message_bytes.to_le_bytes())?;
            data.write_all(&h.max_in_flight.to_le_bytes())?;
            data.write_all(&h.max_in_flight_bytes.to_le_bytes())?;
            data.write_all(&[u8::from(h.shared_memory)])?;
            data.write_all(&h.pixel_formats.to_le_bytes())?;
        }
        if !data.is_empty() {
            return Err(Error::InternalError);
        }
        output.write_all(&bytes[..header])?;
        output.write_all(&self.payload)?;
        output.flush()?;
        Ok(())
    }

    pub(super) fn read(input: &mut impl Read, greeting: bool) -> Result<Self, Error> {
        let header = if greeting { HELLO_BYTES } else { CONTROL_BYTES };
        let len = u32::from_le_bytes(take(input)?) as usize;
        if len != header - 4
            && (greeting || !(CONTROL_BYTES - 4 + 8..=MAX_FRAME_BYTES - 4).contains(&len))
        {
            return Err(Error::Corrupt);
        }
        let mut bytes = [0; HELLO_BYTES - 4];
        input.read_exact(&mut bytes[..header - 4])?;
        let mut data = &bytes[..header - 4];
        let [op, status] = take(&mut data)?;
        let op = Op::decode(op)?;
        if op.greeting() != greeting {
            return Err(Error::Corrupt);
        }
        let mut frame = Self {
            op,
            status: Status::decode(status)?,
            request: u64::from_le_bytes(take(&mut data)?),
            generation: u128::from_le_bytes(take(&mut data)?),
            session: u128::from_le_bytes(take(&mut data)?),
            document: u64::from_le_bytes(take(&mut data)?),
            hello: None,
            payload: Vec::new(),
        };
        if greeting {
            frame.hello = Some(Handshake {
                protocol: u16::from_le_bytes(take(&mut data)?),
                build: u64::from_le_bytes(take(&mut data)?),
                features: u64::from_le_bytes(take(&mut data)?),
                max_message_bytes: u32::from_le_bytes(take(&mut data)?),
                max_in_flight: u32::from_le_bytes(take(&mut data)?),
                max_in_flight_bytes: u64::from_le_bytes(take(&mut data)?),
                shared_memory: match take::<1>(&mut data)?[0] {
                    0 => false,
                    1 => true,
                    _ => return Err(Error::Corrupt),
                },
                pixel_formats: u32::from_le_bytes(take(&mut data)?),
            });
        }
        if !data.is_empty() {
            return Err(Error::Corrupt);
        }
        let size = len - (header - 4);
        frame.check_size(size)?;
        frame
            .payload
            .try_reserve_exact(size)
            .map_err(|_| Error::ResourceLimit)?;
        frame.payload.resize(size, 0);
        input.read_exact(&mut frame.payload)?;
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_codes_stay_unassigned() {
        for code in [8, 9, 10, 44, 45] {
            assert!(matches!(Op::decode(code), Err(Error::Corrupt)));
        }
        for code in [9, 10] {
            assert!(matches!(Status::decode(code), Err(Error::Corrupt)));
        }
    }

    fn sample(op: Op) -> Frame {
        Frame {
            op,
            status: Status::Conflict,
            request: 0x0d0c_0b0a_0908_0706,
            generation: 0x1d1c_1b1a_1918_1716_1514_1312_1110_0f0e,
            session: 0x2d2c_2b2a_2928_2726_2524_2322_2120_1f1e,
            document: 0x3534_3332_3130_2f2e,
            payload: Vec::new(),
            hello: op.greeting().then_some(Handshake {
                protocol: 0x3736,
                build: 0x3f3e_3d3c_3b3a_3938,
                features: 0x4746_4544_4342_4140,
                max_message_bytes: 0x4b4a_4948,
                max_in_flight: 0x4f4e_4d4c,
                max_in_flight_bytes: 0x5756_5554_5352_5150,
                shared_memory: op == Op::Start,
                pixel_formats: 0x5c5b_5a59,
            }),
        }
    }

    #[test]
    fn wire_layout_and_all_fields_round_trip() -> Result<(), Error> {
        assert_eq!((CONTROL_BYTES, HELLO_BYTES), (54, 93));
        for (op, code, len) in [
            (Op::Start, 0, 93),
            (Op::Standby, 1, 93),
            (Op::Batch, 11, 93),
            (Op::CloseDocument, 5, 54),
        ] {
            let frame = sample(op);
            let mut bytes = Vec::new();
            frame.write(&mut bytes)?;
            let mut expected: Vec<u8> = (0..len).collect();
            expected[..6].copy_from_slice(&[len - 4, 0, 0, 0, code, 4]);
            if len == 93 {
                expected[88] = u8::from(op == Op::Start);
            }
            assert_eq!(bytes, expected);
            let decoded = Frame::read(&mut bytes.as_slice(), len == 93)?;
            assert_eq!(decoded.op, op);
            assert_eq!(decoded.status, frame.status);
            assert_eq!(decoded.request, frame.request);
            assert_eq!(decoded.generation, frame.generation);
            assert_eq!(decoded.session, frame.session);
            assert_eq!(decoded.document, frame.document);
            assert_eq!(decoded.hello, frame.hello);
        }
        Ok(())
    }

    #[test]
    fn truncated_frames_report_unexpected_eof_at_every_boundary() -> Result<(), Error> {
        for op in [Op::Standby, Op::OpenSession] {
            let mut bytes = Vec::new();
            sample(op).write(&mut bytes)?;
            for end in 0..bytes.len() {
                assert!(matches!(
                    Frame::read(&mut &bytes[..end], op.greeting()),
                    Err(Error::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_lengths_phases_and_codes_are_rejected() -> Result<(), Error> {
        for (op, wrong_phase) in [(Op::Start, Op::Shutdown), (Op::Shutdown, Op::Standby)] {
            let mut bytes = Vec::new();
            sample(op).write(&mut bytes)?;
            let greeting = op.greeting();
            let corrupt = |mut input: &[u8]| {
                assert!(matches!(
                    Frame::read(&mut input, greeting),
                    Err(Error::Corrupt)
                ));
            };
            assert!(matches!(
                Frame::read(&mut bytes.as_slice(), !greeting),
                Err(Error::Corrupt)
            ));
            let len = bytes.len() as u32 - 4;
            for invalid in [0, len - 1, len + 1, u32::MAX] {
                corrupt(&invalid.to_le_bytes());
            }
            for (offset, value) in [
                (4, wrong_phase as u8),
                (4, 8),
                (4, 10),
                (4, 44),
                (4, 45),
                (5, 9),
            ] {
                let mut invalid = bytes.clone();
                invalid[offset] = value;
                corrupt(&invalid);
            }
            if greeting {
                bytes[88] = 2;
                corrupt(&bytes);
            }
        }
        Ok(())
    }

    #[test]
    fn greeting_and_control_are_consumed_separately() -> Result<(), Error> {
        let mut bytes = Vec::new();
        sample(Op::Start).write(&mut bytes)?;
        sample(Op::Takeover).write(&mut bytes)?;
        let mut input = bytes.as_slice();
        assert_eq!(Frame::read(&mut input, true)?.op, Op::Start);
        assert_eq!(input, &bytes[HELLO_BYTES..]);
        assert_eq!(Frame::read(&mut input, false)?.op, Op::Takeover);
        assert!(input.is_empty());
        Ok(())
    }

    #[test]
    fn incompatible_payload_is_rejected_before_writing() {
        let mut greeting = sample(Op::Standby);
        let mut control = sample(Op::NewDocument);
        std::mem::swap(&mut greeting.hello, &mut control.hello);
        for frame in [greeting, control] {
            let mut bytes = Vec::new();
            assert!(matches!(frame.write(&mut bytes), Err(Error::Corrupt)));
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn payload_extent_is_checked_before_allocation_and_stops_at_the_next_frame() -> Result<(), Error>
    {
        let mut frame = Frame::new(Op::Restore, 4, 5);
        frame.session = 6;
        frame.document = 7;
        frame.payload.resize(MAX_FRAME_BYTES - CONTROL_BYTES, 42);
        let mut stream = Vec::new();
        frame.write(&mut stream)?;
        assert_eq!(stream.len(), MAX_FRAME_BYTES);
        let mut stale = Frame::new(Op::Redo, 5, 5);
        stale.status = Status::StaleRevision;
        stale.session = 6;
        stale.document = 7;
        stale.write(&mut stream)?;
        let mut input = stream.as_slice();
        let decoded = Frame::read(&mut input, false)?;
        assert_eq!(decoded.payload, frame.payload);
        assert_eq!(input.len(), CONTROL_BYTES);
        assert!(matches!(
            Frame::read(&mut input, false)?.status.check(),
            Err(Error::StaleRevision)
        ));
        assert!(input.is_empty());
        frame.payload.push(0);
        let mut output = Vec::new();
        assert!(matches!(frame.write(&mut output), Err(Error::Corrupt)));
        assert!(output.is_empty());
        let excessive = (MAX_FRAME_BYTES as u32 - 4 + 1).to_le_bytes();
        assert!(matches!(
            Frame::read(&mut &excessive[..], false),
            Err(Error::Corrupt)
        ));
        assert!(
            matches!(Frame::read(&mut &stream[..MAX_FRAME_BYTES - 1], false), Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
        for (op, status) in [
            (Op::Restore, Status::Conflict),
            (Op::CloseDocument, Status::Success),
        ] {
            stream[4] = op as u8;
            stream[5] = status as u8;
            assert!(matches!(
                Frame::read(&mut &stream[..CONTROL_BYTES], false),
                Err(Error::Corrupt)
            ));
        }
        Ok(())
    }
}
