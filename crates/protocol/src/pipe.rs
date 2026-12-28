//! A fresh, local, single-instance Windows pipe for one host/desktop pair.
use std::{io, os::windows::io::AsRawHandle, ptr};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
    },
    System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
};

fn name(pid: u32) -> String {
    format!(r"\\.\pipe\EasyCatty.session.{pid}")
}

pub fn listen() -> io::Result<NamedPipeServer> {
    // Protected DACL: only the pipe owner. Also check the live child PID before writing.
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
    let mut desc = ptr::null_mut();
    // SAFETY: NUL-terminated SDDL, valid output pointer, allocation freed after CreateNamedPipe.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut desc,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: desc,
            bInheritHandle: 0,
        };
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                name(std::process::id()),
                ptr::from_mut(&mut attrs).cast(),
            );
        LocalFree(desc);
        server
    }
}

pub fn verify_desktop(server: &NamedPipeServer, expected: u32) -> io::Result<()> {
    let mut pid = 0;
    // SAFETY: server owns the live pipe for the duration of this call.
    let ok = unsafe { GetNamedPipeClientProcessId(server.as_raw_handle(), &mut pid) };
    if ok == 0 || pid != expected {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

// Check the image before displaying a credential prompt. The server PID argument
// alone is not proof that the local client was started by EasyCatty.
pub fn verify_host_image(pid: u32) -> io::Result<()> {
    use std::{
        ffi::OsString,
        os::windows::{
            ffi::OsStringExt,
            io::{FromRawHandle, OwnedHandle},
        },
        path::PathBuf,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    let expected = std::env::current_exe()?.with_file_name("session-host.exe");
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: non-null OpenProcess handles are closed by OwnedHandle; len is in WCHARs.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle::from_raw_handle(raw);
        if QueryFullProcessImageNameW(process.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len)
            == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let path = PathBuf::from(OsString::from_wide(&buffer[..len as usize]));
    if path.canonicalize()? != expected.canonicalize()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub fn connect(host: u32) -> io::Result<NamedPipeClient> {
    let client = ClientOptions::new().open(name(host))?;
    let mut pid = 0;
    // SAFETY: client owns the live pipe for the duration of this call.
    let ok = unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut pid) };
    if ok == 0 || pid != host {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn checks_both_peers() {
        let pid = std::process::id();
        let server = listen().unwrap();
        let _client = connect(pid).unwrap();
        server.connect().await.unwrap();
        assert!(verify_desktop(&server, 0).is_err());
        verify_desktop(&server, pid).unwrap();
    }
}
