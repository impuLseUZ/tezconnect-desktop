//! A named pipe both ends use from two threads at once: one reads while another writes.
//! That needs overlapped I/O; on an ordinary handle a waiting read holds up every write.

use std::io;

use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_ACCESS_RIGHTS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeClientSessionId,
    GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::{HRESULT, HSTRING};

const BUFFER: u32 = 1024 * 1024;
/// Read and write, without the right to create further instances of the pipe (which
/// `GENERIC_WRITE` would include).
const CLIENT_ACCESS: u32 = 0x0012_019B;
/// Pieces of a long message.
const CHUNK: usize = 4 * 1024 * 1024;

pub struct Pipe(HANDLE);

// A kernel handle may be used from any thread; every operation has its own OVERLAPPED.
unsafe impl Send for Pipe {}
unsafe impl Sync for Pipe {}

/// Closes a handle when dropped.
pub struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle belongs to this value alone.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn is(error: &windows::core::Error, code: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    error.code() == HRESULT::from_win32(code.0)
}

impl Pipe {
    /// Creates the only instance of a pipe that `user` (a SID in text form) may open.
    /// Fails when the name is already taken.
    pub fn create(name: &str, user: &str) -> windows::core::Result<Self> {
        let rights = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;{CLIENT_ACCESS:#x};;;{user})"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: valid text and out-pointer; the descriptor is freed below, after use.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(&rights, SDDL_REVISION_1, &mut descriptor, None)?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let handle = CreateNamedPipeW(
                &HSTRING::from(name),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                Some(&attributes),
            );
            let error = windows::core::Error::from_thread();
            LocalFree(Some(HLOCAL(descriptor.0)));
            if handle.is_invalid() { Err(error) } else { Ok(Self(handle)) }
        }
    }

    /// Opens the pipe. The other side learns who this is but cannot act as this user.
    pub fn open(name: &str) -> windows::core::Result<Self> {
        // SAFETY: valid name; the handle is owned by the result.
        let handle = unsafe {
            CreateFileW(
                &HSTRING::from(name),
                GENERIC_ACCESS_RIGHTS(CLIENT_ACCESS).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )?
        };
        Ok(Self(handle))
    }

    /// Takes over a handle that belongs to this process.
    pub fn from_handle(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }

    /// Waits until a program opens the pipe.
    pub fn accept(&self) -> io::Result<()> {
        self.overlapped(|overlapped| {
            // SAFETY: `overlapped` stays valid until the operation ends.
            match unsafe { ConnectNamedPipe(self.0, Some(overlapped)) } {
                // Opened between creating the pipe and waiting for it.
                Err(e) if is(&e, ERROR_PIPE_CONNECTED) => Ok(false),
                other => other.map(|()| true),
            }
        })
        .map(|_| ())
    }

    pub fn disconnect(&self) {
        // SAFETY: plain call on our handle.
        let _ = unsafe { DisconnectNamedPipe(self.0) };
    }

    /// Ends whatever waits on this end of the pipe, with an error.
    pub fn cancel(&self) {
        // SAFETY: plain call on our handle.
        let _ = unsafe { CancelIoEx(self.0, None) };
    }

    /// Process and Windows session of the program at the other end (server side).
    pub fn client(&self) -> windows::core::Result<(u32, u32)> {
        let (mut process, mut session) = (0, 0);
        // SAFETY: valid out-pointers.
        unsafe {
            GetNamedPipeClientProcessId(self.0, &mut process)?;
            GetNamedPipeClientSessionId(self.0, &mut session)?;
        }
        Ok((process, session))
    }

    /// The process that created the pipe (client side).
    pub fn server_process(&self) -> windows::core::Result<u32> {
        let mut process = 0;
        // SAFETY: valid out-pointer.
        unsafe { GetNamedPipeServerProcessId(self.0, &mut process)? };
        Ok(process)
    }

    pub fn read_exact(&self, buffer: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buffer.len() {
            let end = buffer.len().min(done + CHUNK);
            let part = &mut buffer[done..end];
            // SAFETY: `part` and `overlapped` outlive the operation: `overlapped()` waits.
            let read = self.overlapped(|o| unsafe { ReadFile(self.0, Some(part), None, Some(o)) }.map(|()| true))?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += read;
        }
        Ok(())
    }

    pub fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let part = &data[..data.len().min(CHUNK)];
            // SAFETY: as in `read_exact`.
            let written = self.overlapped(|o| unsafe { WriteFile(self.0, Some(part), None, Some(o)) }.map(|()| true))?;
            data = &data[written..];
        }
        Ok(())
    }

    /// Starts an operation and waits for its end; returns the bytes moved. `start` says
    /// whether there is anything to wait for.
    fn overlapped(&self, start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<bool>) -> io::Result<usize> {
        // SAFETY: an event of its own, closed at the end; `overlapped` is not touched
        // until GetOverlappedResult says that the operation is over.
        unsafe {
            let event = Owned(CreateEventW(None, true, false, None)?);
            let mut overlapped = OVERLAPPED { hEvent: event.0, ..Default::default() };
            match start(&mut overlapped) {
                Ok(true) => {}
                Ok(false) => return Ok(0),
                Err(e) if is(&e, ERROR_IO_PENDING) => {}
                Err(e) => return Err(e.into()),
            }
            let mut moved = 0;
            GetOverlappedResult(self.0, &overlapped, &mut moved, true)?;
            Ok(moved as usize)
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // SAFETY: the handle belongs to this value alone.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::Duration;

    use super::*;
    use crate::service::manage::current_user;

    /// Both ends of a new pipe.
    pub fn pair(name: &str) -> (Pipe, Pipe) {
        let name = format!(r"\\.\pipe\tezconnect-test-{}-{name}", std::process::id());
        let server = Pipe::create(&name, &current_user().unwrap()).unwrap();
        let client = Pipe::open(&name).unwrap();
        server.accept().unwrap();
        (server, client)
    }

    #[test]
    fn a_waiting_read_does_not_hold_up_a_write() {
        let (server, client) = pair("duplex");
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut got = [0; 3];
                client.read_exact(&mut got).map(|()| got)
            });
            std::thread::sleep(Duration::from_millis(100));
            client.write_all(b"question").unwrap();
            let mut got = [0; 8];
            server.read_exact(&mut got).unwrap();
            assert_eq!(&got, b"question");
            server.write_all(b"yes").unwrap();
            assert_eq!(&reader.join().unwrap().unwrap(), b"yes");
        });
    }

    #[test]
    fn a_waiting_read_ends_when_cancelled_or_when_the_other_end_goes() {
        let (server, client) = pair("cancel");
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| client.read_exact(&mut [0; 1]));
            std::thread::sleep(Duration::from_millis(100));
            client.cancel();
            assert!(reader.join().unwrap().is_err());
        });
        drop(client);
        assert!(server.read_exact(&mut [0; 1]).is_err());
    }

    #[test]
    fn the_name_can_be_taken_once_and_both_ends_know_each_other() {
        let name = format!(r"\\.\pipe\tezconnect-test-{}-once", std::process::id());
        let user = current_user().unwrap();
        let server = Pipe::create(&name, &user).unwrap();
        assert!(Pipe::create(&name, &user).is_err());
        let client = Pipe::open(&name).unwrap();
        server.accept().unwrap();
        assert_eq!(server.client().unwrap().0, std::process::id());
        assert_eq!(client.server_process().unwrap(), std::process::id());
        // Only one program at a time.
        assert!(Pipe::open(&name).is_err());
    }
}
