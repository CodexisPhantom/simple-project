//! Datagram payload cap and the allocation-free receive buffer.

use std::fmt;

use sixm_proto::limits::MAX_DATAGRAM_PAYLOAD;

use crate::{NetError, Result};

/// Clamps the configured payload cap to [`MAX_DATAGRAM_PAYLOAD`] and the peer's
/// negotiated `max_datagram_size()`.
///
/// `None` means datagrams are unsupported or disabled and yields a cap of zero.
pub fn clamp_datagram_payload(
    configured: usize,
    negotiated_max_datagram_size: Option<usize>,
) -> usize {
    let configured = configured.min(MAX_DATAGRAM_PAYLOAD);
    match negotiated_max_datagram_size {
        Some(negotiated) => configured.min(negotiated),
        None => 0,
    }
}

/// Checks the payload against the clamped cap before calling `send`, so an
/// oversized payload never reaches the transport.
pub(crate) fn send_datagram_checked(
    configured: usize,
    negotiated_max_datagram_size: Option<usize>,
    payload: &[u8],
    send: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    let cap = clamp_datagram_payload(configured, negotiated_max_datagram_size);
    if payload.len() > cap {
        return Err(NetError::DatagramTooLarge {
            len: payload.len(),
            cap,
        });
    }
    send(payload)
}

/// One received unreliable datagram copied into fixed storage.
///
/// Construction copies at most [`MAX_DATAGRAM_PAYLOAD`] bytes onto the stack
/// and never allocates, which keeps the receive path allocation-free (B8).
#[derive(Clone)]
pub struct Datagram {
    len: usize,
    buf: [u8; MAX_DATAGRAM_PAYLOAD],
}

impl Datagram {
    /// Copies `bytes` into fixed storage if it fits within `max_payload`
    /// clamped to [`MAX_DATAGRAM_PAYLOAD`].
    pub fn from_slice(bytes: &[u8], max_payload: usize) -> Result<Self> {
        let cap = max_payload.min(MAX_DATAGRAM_PAYLOAD);
        if bytes.len() > cap {
            return Err(NetError::DatagramTooLarge {
                len: bytes.len(),
                cap,
            });
        }
        let mut buf = [0u8; MAX_DATAGRAM_PAYLOAD];
        buf[..bytes.len()].copy_from_slice(bytes);
        Ok(Self {
            len: bytes.len(),
            buf,
        })
    }

    /// The received payload bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Payload length in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the payload is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl AsRef<[u8]> for Datagram {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl fmt::Debug for Datagram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Datagram").field("len", &self.len).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{clamp_datagram_payload, send_datagram_checked};
    use crate::NetError;
    use sixm_proto::limits::MAX_DATAGRAM_PAYLOAD;

    #[test]
    fn payload_cap_is_clamped_to_the_negotiated_maximum() {
        assert_eq!(clamp_datagram_payload(MAX_DATAGRAM_PAYLOAD, Some(900)), 900);
        assert_eq!(
            clamp_datagram_payload(MAX_DATAGRAM_PAYLOAD, Some(MAX_DATAGRAM_PAYLOAD + 100)),
            MAX_DATAGRAM_PAYLOAD
        );
        assert_eq!(clamp_datagram_payload(MAX_DATAGRAM_PAYLOAD, None), 0);
        assert_eq!(
            clamp_datagram_payload(MAX_DATAGRAM_PAYLOAD + 48, Some(4096)),
            MAX_DATAGRAM_PAYLOAD
        );
    }

    #[test]
    fn send_over_the_clamped_cap_is_refused_before_reaching_the_transport() {
        let mut reached_transport = false;
        let payload = [0u8; 901];
        let result = send_datagram_checked(MAX_DATAGRAM_PAYLOAD, Some(900), &payload, |_| {
            reached_transport = true;
            Ok(())
        });
        assert!(matches!(
            result,
            Err(NetError::DatagramTooLarge { len: 901, cap: 900 })
        ));
        assert!(!reached_transport);
    }

    #[test]
    fn send_at_the_clamped_cap_reaches_the_transport() {
        let mut reached_transport = false;
        let payload = [0u8; 900];
        let result = send_datagram_checked(MAX_DATAGRAM_PAYLOAD, Some(900), &payload, |bytes| {
            reached_transport = true;
            assert_eq!(bytes.len(), 900);
            Ok(())
        });
        assert!(result.is_ok());
        assert!(reached_transport);
    }
}
