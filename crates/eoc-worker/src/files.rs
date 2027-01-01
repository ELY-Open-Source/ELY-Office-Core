use std::fs::File;

use eoc::Credential;
use eoc::model::quota::{Limits, Report};

use crate::client::{
    DocumentHandle, SessionHandle, Worker, background, locate, refuse, with_credential,
};
use crate::codec::{Body, Fields};
use crate::link::Bulk;
use crate::process::Refusal;
use crate::sandbox::{self, Access};
use crate::wire::{Frame, Op};
use crate::{Error, Failure, tasks};

/// The worker finished writing the lent file. The host still has to commit it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Staged {
    pub revision: u64,
    pub bytes: u64,
}

/// Limits of one session with the peaks and first refusal of its last measured task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quotas {
    pub limits: Limits,
    pub last_task: Report,
}

impl Worker {
    /// Sends a request together with one open file. If the request never arrives, the worker
    /// does not keep the file open either.
    fn lend(&mut self, frame: Frame, file: &File, access: Access) -> Result<Frame, Refusal> {
        background(|| self.grant(frame, file, access))
    }

    fn grant(&mut self, mut frame: Frame, file: &File, access: Access) -> Result<Frame, Refusal> {
        self.connected(frame.op)?;
        let number = self.lent.checked_add(1).ok_or(Error::ResourceLimit)?;
        let lifeline = self.lifeline.as_ref().ok_or(Error::InvalidHandle)?;
        let granted = sandbox::grant(&self.child, lifeline, file, access, number);
        let granted = granted.map_err(|error| {
            let (op, kind, os) = (frame.op, error.kind(), error.raw_os_error());
            eprintln!("stage=lend_file op={op:?} kind={kind:?} os={os:?}");
            Error::from(error)
        })?;
        self.lent = number;
        frame.payload.extend_from_slice(&granted.to_le_bytes());
        let ticket = match self.issue(frame) {
            Ok(ticket) => ticket,
            Err(error) => {
                self.reclaim(granted);
                return Err(error.into());
            }
        };
        match self.collect(ticket) {
            Ok(reply) => {
                self.settle(ticket)?;
                refuse(reply)
            }
            Err(error) => {
                if self.unreceived(ticket).is_some() {
                    self.reclaim(granted);
                }
                Err(error.into())
            }
        }
    }

    fn reclaim(&self, granted: u64) {
        if let Err(error) = sandbox::reclaim(&self.child, granted) {
            eprintln!("stage=reclaim os={:?}", error.raw_os_error());
        }
    }

    /// Opens a file of the host without copying it over the link. The worker learns neither its
    /// name nor its folder. Bytes that are only in memory go through `share` and `open_document`.
    pub fn open_file(
        &mut self,
        session: SessionHandle,
        file: &File,
    ) -> Result<DocumentHandle, Failure> {
        self.open_lent(session, file, None)
    }

    /// As `open_file`, for an encrypted file.
    pub fn open_protected_file(
        &mut self,
        session: SessionHandle,
        file: &File,
        credential: &Credential,
    ) -> Result<DocumentHandle, Failure> {
        self.open_lent(session, file, Some(credential))
    }

    pub(super) fn open_lent(
        &mut self,
        session: SessionHandle,
        file: &File,
        credential: Option<&Credential>,
    ) -> Result<DocumentHandle, Failure> {
        let payload = with_credential(Body::default(), credential)?;
        let frame = self.frame(Op::OpenFile, self.authorize(session)?, 0, payload);
        let reply = self
            .lend(frame, file, Access::Read)
            .map_err(|refusal| locate(refusal, None, None))?;
        Ok(self.created(&reply))
    }

    /// Writes one revision to a temporary file that the host opened next to the target.
    pub fn save_file(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        revision: u64,
        scratch: &File,
    ) -> Result<Staged, Failure> {
        let (token, number) = self.target(session, document)?;
        let payload = Body::default().u64(revision).finish();
        let frame = self.frame(Op::SaveFile, token, number, payload);
        let reply = self
            .lend(frame, scratch, Access::Write)
            .map_err(|refusal| locate(refusal, Some(number), Some(revision)))?;
        let mut fields = Fields(&reply.payload);
        let bytes = fields.u64()?;
        fields.end()?;
        Ok(Staged { revision, bytes })
    }

    /// Replaces the limits of a session. They apply to every later task on its documents.
    pub fn set_limits(&mut self, session: SessionHandle, limits: Limits) -> Result<(), Error> {
        let payload = tasks::encode_limits(Body::default(), &limits).finish();
        let frame = self.frame(Op::SetLimits, self.authorize(session)?, 0, payload);
        self.write(frame).map_err(|refusal| refusal.error)?;
        Ok(())
    }

    pub fn quotas(&mut self, session: SessionHandle) -> Result<Quotas, Error> {
        let frame = self.frame(Op::Quotas, self.authorize(session)?, 0, Vec::new());
        let reply = self
            .read(frame, Bulk::None)
            .map_err(|refusal| refusal.error)?;
        let (limits, last_task) = tasks::decode_report(&reply.payload)?;
        Ok(Quotas { limits, last_task })
    }
}
