//! Reading screen buffers that live on the GPU through the CPU.

use crate::capture::DmaBuf;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::ptr;

/// Memory layouts of screen buffers that the CPU can read: rows one after the
/// other, or not said.
const READABLE_LAYOUTS: [u64; 2] = [0, 0x00ff_ffff_ffff_ffff];

/// A screencast goes round a handful of buffers.
const MAX_MAPPINGS: usize = 16;

/// Which buffer a file descriptor stands for. The descriptor's number says
/// nothing: it is handed out again as soon as it is closed.
type BufferId = (u64, u64);

struct Mapping {
    id: BufferId,
    address: *mut libc::c_void,
    len: usize,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.address, self.len) };
    }
}

/// Buffers mapped into memory, the one used last at the end. Mapping a
/// buffer again for every frame would be slow.
#[derive(Default)]
pub(super) struct Mappings(Vec<Mapping>);

impl Mappings {
    /// The first pixel of a screen buffer. Valid until the next call.
    pub(super) fn pixels(&mut self, buffer: &DmaBuf) -> Result<*const u8, String> {
        if !READABLE_LAYOUTS.contains(&buffer.modifier) {
            return Err("the GPU driver cannot read the compositor's screen buffers".into());
        }
        let (start, _) = self.map(buffer.fd.as_fd(), buffer.len())?;
        Ok(unsafe { start.add(buffer.offset as usize) })
    }

    /// The start of a buffer and how many bytes can be read there, at least
    /// `len`. Valid until the next call.
    fn map(&mut self, fd: BorrowedFd, len: usize) -> Result<(*const u8, usize), String> {
        let id = identify(fd)?;
        let known = self.0.iter().position(|mapping| mapping.id == id).map(|at| self.0.remove(at));
        let mapping = match known {
            Some(mapping) if mapping.len >= len => mapping,
            _ => {
                if self.0.len() >= MAX_MAPPINGS {
                    self.0.remove(0);
                }
                open(fd, id, len)?
            }
        };
        let found = (mapping.address as *const u8, mapping.len);
        self.0.push(mapping);
        Ok(found)
    }
}

fn identify(fd: BorrowedFd) -> Result<BufferId, String> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(format!("the screen buffer is gone: {}", std::io::Error::last_os_error()));
    }
    let stat = unsafe { stat.assume_init() };
    Ok((stat.st_dev, stat.st_ino))
}

fn open(fd: BorrowedFd, id: BufferId, len: usize) -> Result<Mapping, String> {
    // Reading past the end of the buffer would kill the process.
    let size = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END) };
    if size >= 0 && (size as usize) < len {
        return Err(format!("the screen buffer holds {} bytes, {} are needed", size, len));
    }
    let address = unsafe { libc::mmap(ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
    if address == libc::MAP_FAILED {
        return Err(format!("cannot read the screen buffer: {}", std::io::Error::last_os_error()));
    }
    Ok(Mapping { id, address, len })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};

    fn buffer(value: u8, len: usize) -> OwnedFd {
        let fd = unsafe { libc::memfd_create(c"scythe-test".as_ptr(), 0) };
        assert!(fd >= 0);
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        file.write_all(&vec![value; len]).unwrap();
        file.into()
    }

    fn first_byte(mappings: &mut Mappings, fd: &OwnedFd, len: usize) -> u8 {
        unsafe { *mappings.map(fd.as_fd(), len).unwrap().0 }
    }

    /// Mappings were kept by descriptor number. PipeWire closes its buffers
    /// when the screen's mode changes, the next ones get the same numbers,
    /// and the recording showed the old picture.
    #[test]
    fn test_a_new_buffer_with_an_old_number_is_read_afresh() {
        let mut mappings = Mappings::default();
        let old = buffer(1, 4096);
        assert_eq!(first_byte(&mut mappings, &old, 4096), 1);
        // Put another buffer on the same number. dup2 closes the old one and
        // puts the new one there in one step. Closing first left the number
        // free for a moment, another test's thread was given it, and the
        // dup2 then closed that test's file under it: the test binary
        // aborted with "owned file descriptor already closed".
        let number = old.into_raw_fd();
        let new = buffer(2, 4096);
        assert_eq!(unsafe { libc::dup2(new.as_raw_fd(), number) }, number);
        let new = unsafe { OwnedFd::from_raw_fd(number) };
        assert_eq!(first_byte(&mut mappings, &new, 4096), 2);
    }

    #[test]
    fn test_a_buffer_is_mapped_once() {
        let mut mappings = Mappings::default();
        let one = buffer(1, 8192);
        let copy = one.try_clone().unwrap();
        let first = mappings.map(one.as_fd(), 4096).unwrap();
        assert_eq!(mappings.map(copy.as_fd(), 4096).unwrap(), first);
        // Needing more of it maps it anew instead of reading past the end.
        assert_eq!(mappings.map(one.as_fd(), 8192).unwrap().1, 8192);
        assert_eq!(mappings.0.len(), 1);
    }

    #[test]
    fn test_a_buffer_that_is_too_small_is_refused() {
        assert!(Mappings::default().map(buffer(1, 100).as_fd(), 4096).is_err());
    }

    #[test]
    fn test_the_buffer_unused_for_longest_makes_room() {
        let mut mappings = Mappings::default();
        let buffers: Vec<OwnedFd> = (0..=MAX_MAPPINGS as u8).map(|i| buffer(i, 4096)).collect();
        for fd in &buffers[..MAX_MAPPINGS] {
            first_byte(&mut mappings, fd, 4096);
        }
        // The first one is used again, so the second has to go.
        first_byte(&mut mappings, &buffers[0], 4096);
        first_byte(&mut mappings, &buffers[MAX_MAPPINGS], 4096);
        let kept: Vec<BufferId> = mappings.0.iter().map(|mapping| mapping.id).collect();
        assert_eq!(kept.len(), MAX_MAPPINGS);
        assert!(kept.contains(&identify(buffers[0].as_fd()).unwrap()));
        assert!(!kept.contains(&identify(buffers[1].as_fd()).unwrap()));
    }
}
