use super::ledger::Owner;
use super::{BlockKey, Category, Ledger};

/// Reserved bytes, returned when dropped.
#[derive(Debug, Default)]
#[must_use]
pub struct Charge {
    home: Option<(Ledger, Owner, Category)>,
    bytes: u64,
}

impl Charge {
    pub(super) fn new(ledger: &Ledger, owner: Owner, category: Category, bytes: u64) -> Self {
        Self {
            home: Some((ledger.clone(), owner, category)),
            bytes,
        }
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Return everything above the given size.
    pub fn shrink(&mut self, bytes: u64) {
        if bytes < self.bytes {
            self.adjust(bytes);
        }
    }

    /// Record the actual size of memory that already exists, whatever the limits are.
    pub fn adjust(&mut self, bytes: u64) {
        if let Some((ledger, owner, category)) = &self.home {
            let mut state = ledger.lock();
            if bytes > self.bytes {
                state.add(*owner, *category, bytes - self.bytes);
                state.mark_peak(*owner);
            } else {
                state.sub(*owner, *category, self.bytes - bytes);
            }
        }
        self.bytes = bytes;
    }

    /// Take over the bytes of a charge from the same ledger, under this owner and category.
    pub fn merge(&mut self, mut other: Self) {
        let Some((ledger, owner, category)) = &self.home else {
            *self = other;
            return;
        };
        if let Some((_, from, kind)) = other.home.take() {
            let to = (*owner, *category);
            ledger.lock().transfer((from, kind), to, other.bytes);
            self.bytes += other.bytes;
        }
    }

    pub(crate) fn split(&mut self, bytes: u64, category: Category) -> Self {
        let bytes = bytes.min(self.bytes);
        self.bytes -= bytes;
        let home = self.home.as_ref().map(|(ledger, owner, from)| {
            ledger
                .lock()
                .transfer((*owner, *from), (*owner, category), bytes);
            (ledger.clone(), *owner, category)
        });
        Self { home, bytes }
    }

    pub(crate) fn retag(&mut self, category: Category) {
        let bytes = self.bytes;
        *self = self.split(bytes, category);
    }

    // The bytes now belong to a shared block.
    pub(super) fn keep(mut self) {
        self.home = None;
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.adjust(0);
    }
}

/// The charge of a buffer inside a value type. A clone is charged for its own copy.
#[derive(Debug, Default)]
pub struct Room(pub Charge);

impl Clone for Room {
    fn clone(&self) -> Self {
        let mut copy = Charge {
            home: self.0.home.clone(),
            bytes: 0,
        };
        copy.adjust(self.0.bytes);
        Self(copy)
    }
}

impl PartialEq for Room {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Room {}

impl From<Vec<Charge>> for Room {
    fn from(claims: Vec<Charge>) -> Self {
        let mut room = Charge::default();
        claims.into_iter().for_each(|claim| room.merge(claim));
        Self(room)
    }
}

/// One holder's reference to a block that is counted once however many accounts hold it.
#[derive(Debug)]
#[must_use]
pub struct Shared {
    ledger: Ledger,
    owner: Owner,
    key: BlockKey,
}

impl Shared {
    pub(super) fn new(ledger: &Ledger, owner: Owner, key: BlockKey) -> Self {
        Self {
            ledger: ledger.clone(),
            owner,
            key,
        }
    }

    pub(crate) fn key(&self) -> BlockKey {
        self.key
    }
}

impl Clone for Shared {
    fn clone(&self) -> Self {
        self.ledger.rejoin(self.owner, self.key);
        Self::new(&self.ledger, self.owner, self.key)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.ledger.lock().leave(self.key, self.owner);
    }
}
