//! Capturing an X11 screen.

use crate::capture::{Error, Frame, FrameSource};
use xcb::{Connection, shm, x};

/// Permissions for the shared-memory segment holding captured frames.
const SHM_SEGMENT_MODE: libc::c_int = 0o600;


/// Memory shared with the X server, which writes the screen into it.
struct SharedMemory {
    address: *mut u8,
    len: usize,
}

// The memory belongs to this struct alone.
unsafe impl Send for SharedMemory {}

impl SharedMemory {
    /// Creates a segment and has `attach` share it with the other side,
    /// which gets its id and returns whether that worked.
    fn shared_with(len: usize, attach: impl FnOnce(i32) -> bool) -> Option<Self> {
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | SHM_SEGMENT_MODE);
            if id < 0 {
                return None;
            }
            let address = libc::shmat(id, std::ptr::null(), 0);
            let memory = (address as isize != -1).then_some(Self { address: address as *mut u8, len });
            let shared = memory.filter(|_| attach(id));
            // Both sides are attached, or it did not work. Either way the
            // segment should go once nobody uses it. The daemon ends through
            // process::exit, where Drop never runs, and used to leave one
            // screen-sized segment behind each time.
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            shared
        }
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.address, self.len) }
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        unsafe { libc::shmdt(self.address as *const _) };
    }
}

pub struct X11Capture {
    conn: Connection,
    root: x::Window,
    width: u16,
    height: u16,
    /// None copies the screen through the socket, which is slower.
    shared: Option<(shm::Seg, SharedMemory)>,
    last_frame_instant: std::time::Instant,
}

impl X11Capture {
    pub fn new() -> Result<Self, Error> {
        let (conn, screen_num) = Connection::connect(None)?;
        let (root, width, height) = {
            let screen = conn.get_setup().roots().nth(screen_num as usize).ok_or("No screen found")?;
            (screen.root(), screen.width_in_pixels(), screen.height_in_pixels())
        };
        let segment: shm::Seg = conn.generate_id();
        let shared = SharedMemory::shared_with(width as usize * height as usize * 4, |id| {
            let attach = conn.send_request_checked(&shm::Attach { shmseg: segment, shmid: id as u32, read_only: false });
            conn.check_request(attach).is_ok()
        });
        if shared.is_some() {
            println!("X11 MIT-SHM shared memory capture initialized: {}x{}", width, height);
        }
        Ok(Self { conn, root, width, height, shared: shared.map(|memory| (segment, memory)), last_frame_instant: std::time::Instant::now() })
    }
}

impl FrameSource for X11Capture {
    fn next_frame(&mut self) -> Result<Frame, Error> {
        let target_frame_time = std::time::Duration::from_millis(16);
        let elapsed = self.last_frame_instant.elapsed();
        if elapsed < target_frame_time {
            std::thread::sleep(target_frame_time - elapsed);
        }
        self.last_frame_instant = std::time::Instant::now();

        let stride = (self.width as u32) * 4;

        if let Some((segment, memory)) = &self.shared {
            let cookie = self.conn.send_request(&shm::GetImage {
                drawable: x::Drawable::Window(self.root),
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
                plane_mask: u32::MAX,
                format: x::ImageFormat::ZPixmap as u8,
                shmseg: *segment,
                offset: 0,
            });

            self.conn.wait_for_reply(cookie)?;

            let data = memory.bytes().to_vec();
            return Ok(Frame::Raw {
                width: self.width as u32,
                height: self.height as u32,
                stride,
                data: std::sync::Arc::new(data),
            });
        }

        // Fallback to standard GetImage if SHM is not available
        let cookie = self.conn.send_request(&x::GetImage {
            format: x::ImageFormat::ZPixmap,
            drawable: x::Drawable::Window(self.root),
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
            plane_mask: u32::MAX,
        });
        
        let reply = self.conn.wait_for_reply(cookie)?;
        let data = reply.data().to_vec();
        
        Ok(Frame::Raw {
            width: self.width as u32,
            height: self.height as u32,
            stride,
            data: std::sync::Arc::new(data),
        })
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        if let Some((segment, _)) = &self.shared {
            let _ = self.conn.send_request(&shm::Detach { shmseg: *segment });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permissions(id: i32) -> Option<u32> {
        let mut info: libc::shmid_ds = unsafe { std::mem::zeroed() };
        (unsafe { libc::shmctl(id, libc::IPC_STAT, &mut info) } == 0).then_some(info.shm_perm.mode as u32)
    }

    /// The segment holds the contents of the screen. Mode 0777 let any user
    /// on the machine read it, and write into frames being encoded. And it
    /// has to go when the daemon does (28 of 8.3 MB were found on one
    /// machine).
    #[test]
    fn test_the_screen_memory_is_private_and_goes_away() {
        const MARKED_FOR_REMOVAL: u32 = 0o1000;
        let mut id = -1;
        let memory = SharedMemory::shared_with(4096, |segment| {
            id = segment;
            true
        })
        .unwrap();
        let mode = permissions(id).unwrap();
        assert_eq!(mode & 0o777, 0o600, "open to other users");
        assert_ne!(mode & MARKED_FOR_REMOVAL, 0, "stays behind when the daemon exits");
        assert_eq!(memory.bytes().len(), 4096);
        drop(memory);
        assert_eq!(permissions(id), None, "still there");
    }

    #[test]
    fn test_nothing_is_left_when_the_server_refuses() {
        let mut id = -1;
        let memory = SharedMemory::shared_with(4096, |segment| {
            id = segment;
            false
        });
        assert!(memory.is_none());
        assert_eq!(permissions(id), None);
    }
}
