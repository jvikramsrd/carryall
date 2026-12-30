//! Streaming password encryption for archives.
//!
//! File layout: MAGIC(6) | salt(16) | stream-nonce(19) | chunks…
//! Key  = Argon2id(password, salt) -> 32 bytes.
//! Data = XChaCha20-Poly1305 STREAM (BE32), 64 KiB plaintext chunks, each with a
//! 16-byte tag. The last chunk is flagged, so truncation and reordering are detected.

use anyhow::{Result, bail};
use aead_stream::{DecryptorBE32, EncryptorBE32};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use std::io::{self, Read, Write};
use zeroize::{Zeroize, Zeroizing};

pub const MAGIC: &[u8; 6] = b"PBENC1";
const SALT: usize = 16;
const NONCE: usize = 19;
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;

fn derive_key(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    // 64 MiB, 3 passes: slow enough to hurt brute force, fast enough for a GUI.
    let params = Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut *key)
        .map_err(|e| anyhow::anyhow!("key derivation failed: {e}"))?;
    Ok(key)
}

pub struct EncryptWriter<W: Write> {
    inner: W,
    enc: Option<EncryptorBE32<XChaCha20Poly1305>>,
    buf: Vec<u8>,
    failed: bool,
}

impl<W: Write> Drop for EncryptWriter<W> {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

impl<W: Write> EncryptWriter<W> {
    pub fn new(mut inner: W, password: &str) -> Result<Self> {
        let mut salt = [0u8; SALT];
        let mut nonce = [0u8; NONCE];
        getrandom::fill(&mut salt).map_err(|e| anyhow::anyhow!("rng: {e}"))?;
        getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("rng: {e}"))?;
        let key = derive_key(password, &salt)?;
        let cipher = XChaCha20Poly1305::new((&*key).into());
        inner.write_all(MAGIC)?;
        inner.write_all(&salt)?;
        inner.write_all(&nonce)?;
        Ok(Self {
            inner,
            enc: Some(EncryptorBE32::from_aead(cipher, (&nonce).into())),
            buf: Vec::with_capacity(CHUNK + TAG),
            failed: false,
        })
    }

    /// Flush the final (flagged) chunk and return the inner writer.
    pub fn finish(mut self) -> Result<W> {
        if self.failed {
            bail!("encryption failed after an earlier write error");
        }
        let enc = self.enc.take().expect("finish called once");
        if enc.encrypt_last_in_place(&[], &mut self.buf).is_err() {
            self.failed = true;
            self.buf.zeroize();
            bail!("encryption failed");
        }
        let res = self.inner.write_all(&self.buf);
        self.buf.zeroize();
        if let Err(e) = res {
            self.failed = true;
            return Err(e.into());
        }
        // Take inner out cleanly before Drop runs.
        // SAFETY: `finish` consumes `self`; returning `self.inner` via ManuallyDrop avoids partial-move with Drop.
        let mut me = std::mem::ManuallyDrop::new(self);
        me.buf.zeroize();
        // SAFETY: `me` will not be dropped, so moving `inner` and dropping the remaining fields is sound.
        let inner = unsafe { std::ptr::read(&me.inner) };
        unsafe {
            std::ptr::drop_in_place(&mut me.enc);
            std::ptr::drop_in_place(&mut me.buf);
        }
        Ok(inner)
    }
}

impl<W: Write> Write for EncryptWriter<W> {
    fn write(&mut self, mut data: &[u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other("encryption failed after an earlier write error"));
        }
        let total = data.len();
        while !data.is_empty() {
            // A full buffer is only sealed once more data arrives, so the true
            // last chunk is always left for finish().
            if self.buf.len() == CHUNK {
                if self.enc.as_mut().unwrap().encrypt_next_in_place(&[], &mut self.buf).is_err() {
                    self.failed = true;
                    self.buf.zeroize();
                    return Err(io::Error::other("encryption failed"));
                }
                let res = self.inner.write_all(&self.buf);
                self.buf.zeroize();
                if let Err(e) = res {
                    self.failed = true;
                    return Err(e);
                }
            }
            let n = (CHUNK - self.buf.len()).min(data.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
        }
        Ok(total)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(()) // data is only emitted on chunk boundaries / finish()
    }
}

pub struct DecryptReader<R: Read> {
    inner: R,
    dec: Option<DecryptorBE32<XChaCha20Poly1305>>,
    carry: Option<u8>, // 1 lookahead ciphertext byte already read
    plain: Vec<u8>,
    pos: usize,
    done: bool,
    /// Set by the first decryption error. After that every read fails the same way: a reader that already saw
    /// damaged data must never look like a clean end of file, and must not be driven into a consumed decryptor.
    failed: bool,
}

impl<R: Read> Drop for DecryptReader<R> {
    fn drop(&mut self) {
        self.plain.zeroize();
        self.carry = None;
    }
}

impl<R: Read> DecryptReader<R> {
    /// `inner` must be positioned just after the MAGIC bytes.
    pub fn new(mut inner: R, password: &str) -> Result<Self> {
        let mut salt = [0u8; SALT];
        let mut nonce = [0u8; NONCE];
        inner.read_exact(&mut salt)?;
        inner.read_exact(&mut nonce)?;
        let key = derive_key(password, &salt)?;
        let cipher = XChaCha20Poly1305::new((&*key).into());
        let mut r = Self {
            inner,
            dec: Some(DecryptorBE32::from_aead(cipher, (&nonce).into())),
            carry: None,
            plain: Vec::with_capacity(CHUNK + TAG + 1),
            pos: 0,
            done: false,
            failed: false,
        };
        // Decrypt the first chunk now so a wrong password fails with a clear error.
        if r.next_chunk().is_err() {
            bail!("wrong password, or the file is damaged");
        }
        Ok(r)
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let result = self.read_chunk();
        if result.is_err() {
            self.failed = true;
            self.plain.zeroize();
        }
        result
    }

    fn read_chunk(&mut self) -> io::Result<()> {
        let want = CHUNK + TAG;
        // Read up to want+1 bytes: if we get the extra byte, this chunk is not the last.
        self.plain.zeroize();
        let mut got = 0usize;
        if let Some(b) = self.carry.take() {
            self.plain.push(b);
            got = 1;
        }
        self.plain.resize(want + 1, 0);
        while got < want + 1 {
            match self.inner.read(&mut self.plain[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        self.plain.truncate(got);
        let bad = |_| io::Error::new(io::ErrorKind::InvalidData, "decryption failed (wrong password or corrupted data)");
        if self.plain.len() > want {
            self.carry = self.plain.pop();
            self.dec.as_mut().unwrap().decrypt_next_in_place(&[], &mut self.plain).map_err(bad)?;
        } else {
            self.dec.take().unwrap().decrypt_last_in_place(&[], &mut self.plain).map_err(bad)?;
            self.done = true;
        }
        self.pos = 0;
        Ok(())
    }
}

impl<R: Read> Read for DecryptReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "decryption failed (wrong password or corrupted data)"));
        }
        while self.pos >= self.plain.len() {
            if self.done {
                return Ok(0);
            }
            self.next_chunk()?;
        }
        let n = out.len().min(self.plain.len() - self.pos);
        out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(len: usize) {
        let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        let mut w = EncryptWriter::new(Vec::new(), "pw-for-tests").unwrap();
        w.write_all(&data).unwrap();
        let ct = w.finish().unwrap();
        assert_eq!(&ct[..6], MAGIC);
        let mut r = DecryptReader::new(&ct[6..], "pw-for-tests").unwrap();
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, data, "len {len}");
    }

    #[test]
    fn chunk_boundaries() {
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 2 * CHUNK + 5, 5 * CHUNK] {
            roundtrip(len);
        }
    }

    #[test]
    fn wrong_password_rejected() {
        let mut w = EncryptWriter::new(Vec::new(), "right-password").unwrap();
        w.write_all(b"data").unwrap();
        let ct = w.finish().unwrap();
        assert!(DecryptReader::new(&ct[6..], "wrong-password").is_err());
    }

    #[test]
    fn truncation_detected() {
        let mut w = EncryptWriter::new(Vec::new(), "pw-for-tests").unwrap();
        w.write_all(&vec![7u8; 3 * CHUNK]).unwrap();
        let ct = w.finish().unwrap();
        // drop the final chunk exactly
        let cut = ct.len() - (CHUNK + TAG);
        let mut r = DecryptReader::new(&ct[6..cut], "pw-for-tests").unwrap();
        let mut out = Vec::new();
        assert!(r.read_to_end(&mut out).is_err());
    }

    #[test]
    fn a_reader_that_saw_damage_keeps_failing_and_never_panics_or_ends_cleanly() {
        let mut w = EncryptWriter::new(Vec::new(), "pw-for-tests").unwrap();
        w.write_all(&vec![9u8; 3 * CHUNK + 10]).unwrap();
        let mut ct = w.finish().unwrap();
        let last = ct.len() - 1;
        ct[last] ^= 1; // damage the final chunk
        let mut r = DecryptReader::new(&ct[6..], "pw-for-tests").unwrap();
        let mut sink = vec![0u8; 4096];
        let mut failed = false;
        for _ in 0..3 * CHUNK {
            match r.read(&mut sink) {
                Ok(0) => panic!("damaged data must not look like a clean end of file"),
                Ok(_) => {}
                Err(_) => {
                    failed = true;
                    break;
                }
            }
        }
        assert!(failed, "the damaged chunk must be reported");
        for _ in 0..3 {
            assert!(r.read(&mut sink).is_err(), "later reads must fail the same way, not panic or return 0");
        }
    }

    #[test]
    fn interrupted_reads_are_retried_without_poisoning_decrypt_reader() {
        struct FlakyReader<'a> {
            data: &'a [u8],
            pos: usize,
            calls: usize,
        }
        impl Read for FlakyReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.calls += 1;
                if self.calls.is_multiple_of(3) {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "EINTR"));
                }
                let n = buf.len().min(self.data.len() - self.pos).min(1024);
                buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }
        let plain: Vec<u8> = (0..(2 * CHUNK + 77)).map(|i| (i * 17 % 251) as u8).collect();
        let mut w = EncryptWriter::new(Vec::new(), "pw-for-tests").unwrap();
        w.write_all(&plain).unwrap();
        let ct = w.finish().unwrap();
        let mut r = DecryptReader::new(FlakyReader { data: &ct[6..], pos: 0, calls: 0 }, "pw-for-tests").unwrap();
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, plain);
    }

    #[test]
    fn write_error_poisons_encrypt_writer_instead_of_reencrypting_chunk() {
        struct FailOnce {
            failed: bool,
            out: Vec<u8>,
        }
        impl Write for FailOnce {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if !self.failed && buf.len() >= CHUNK {
                    self.failed = true;
                    return Err(io::Error::other("disk error"));
                }
                self.out.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut w = EncryptWriter::new(FailOnce { failed: false, out: Vec::new() }, "pw-for-tests").unwrap();
        w.write_all(&vec![1u8; CHUNK]).unwrap();
        assert!(w.write_all(b"x").is_err(), "chunk flush should fail");
        assert!(w.write_all(b"y").is_err(), "writer must stay poisoned after a write error");
        assert!(w.finish().is_err(), "finish must fail after a write error");
    }
}
