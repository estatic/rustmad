//! `PointId` ↔ 16 байт: UUID — его байты; число — 8 нулей + число BE.

use crate::qdrant::{PointId, QdrantError};

pub fn encode(id: &PointId) -> Result<[u8; 16], QdrantError> {
    match id {
        PointId::Num(n) => {
            let mut b = [0u8; 16];
            b[8..].copy_from_slice(&n.to_be_bytes());
            Ok(b)
        }
        PointId::Uuid(s) => uuid::Uuid::parse_str(s)
            .map(|u| *u.as_bytes())
            .map_err(|_| QdrantError::Decode(format!("bad point id {s:?}"))),
    }
}

pub fn decode(b: [u8; 16]) -> PointId {
    if b[..8] == [0u8; 8] {
        let mut n = [0u8; 8];
        n.copy_from_slice(&b[8..]);
        PointId::Num(u64::from_be_bytes(n))
    } else {
        PointId::Uuid(uuid::Uuid::from_bytes(b).to_string())
    }
}
