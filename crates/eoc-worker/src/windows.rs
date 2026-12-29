use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{self, Stdio};
use std::ptr::null_mut;

use crate::wire::HELLO_BYTES;

use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE},
    Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, GetTokenInformation,
        InitializeAcl, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SECURITY_MAX_SID_SIZE, SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TOKEN_QUERY,
        TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_WRITE_DATA, PIPE_ACCESS_DUPLEX,
        SECURITY_IDENTIFICATION,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeInfo,
            GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_SERVER_END, PIPE_TYPE_BYTE, PIPE_TYPE_MESSAGE, PIPE_WAIT,
        },
        SystemServices::{SE_TOKEN_USER, SECURITY_DESCRIPTOR_REVISION},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const CLIENT_ACCESS: u32 = FILE_GENERIC_READ | FILE_WRITE_DATA;
const ACL_BYTES: usize = size_of::<ACL>()
    + std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart)
    + SECURITY_MAX_SID_SIZE as usize;

fn server(path: &str) -> io::Result<File> {
    let path: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut token = null_mut();
    // SAFETY: 本线程同步查询当前进程，已初始化且对齐的句柄槽只供本次调用独占写入。
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 成功返回的独占令牌句柄无需解引用或对齐，所有权转移一次，任意线程可关闭。
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut user = SE_TOKEN_USER::default();
    let mut length = 0;
    // SAFETY: 令牌在本线程调用期间有效，独占且对齐的零初始化输出区容纳完整用户信息、SID 和独立长度值。
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            (&raw mut user).cast(),
            size_of::<SE_TOKEN_USER>() as u32,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }

    let mut storage = [0u32; ACL_BYTES / size_of::<u32>()];
    let acl = storage.as_mut_ptr().cast();
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let security = (&raw mut descriptor).cast();
    // SAFETY: TokenUser 已填充对齐的 SID，栈上用户、独占零初始化的 DWORD 对齐 ACL 和描述符留在本线程直至建管完成。
    unsafe {
        let sid = user.Anonymous1.TokenUser.User.Sid;
        if InitializeAcl(acl, ACL_BYTES as u32, ACL_REVISION) == 0
            || AddAccessAllowedAce(acl, ACL_REVISION, CLIENT_ACCESS, sid) == 0
            || InitializeSecurityDescriptor(security, SECURITY_DESCRIPTOR_REVISION) == 0
            || SetSecurityDescriptorOwner(security, sid, 0) == 0
            || SetSecurityDescriptorDacl(security, 1, acl, 0) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security,
        bInheritHandle: 0,
    };
    // SAFETY: 已对齐的零结尾名称、属性及其已初始化的 SID 和 ACL 仅供本线程同步调用只读，返回后不保留指针。
    let handle = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            HELLO_BYTES as u32,
            HELLO_BYTES as u32,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 新建的同步管道句柄有效且独占，无指针对齐要求，交给唯一的 File 在任意线程关闭。
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn verify_client(client: &File, parent_pid: u32) -> io::Result<()> {
    let handle = client.as_raw_handle();
    let mut flags = 0;
    let mut pid = 0;
    // SAFETY: 本线程同步借用存活的句柄，两个独占且对齐的 u32 已初始化，未请求的输出传空指针。
    unsafe {
        if GetNamedPipeInfo(handle, &mut flags, null_mut(), null_mut(), null_mut()) == 0
            || GetNamedPipeServerProcessId(handle, &mut pid) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    if flags & (PIPE_SERVER_END | PIPE_TYPE_MESSAGE) != 0 || pid != parent_pid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn endpoints(name: [u8; 16]) -> io::Result<(File, File)> {
    let path = format!(r"\\.\pipe\eoc-{:032x}", u128::from_be_bytes(name));
    let server = server(&path)?;
    let client = File::options()
        .access_mode(CLIENT_ACCESS)
        .share_mode(0)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)?;
    let handle = server.as_raw_handle();
    // SAFETY: 两端均由本线程独占并保持有效，服务端为同步句柄，空指针表示无需异步输出存储或对齐。
    if unsafe { ConnectNamedPipe(handle, null_mut()) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
            return Err(error);
        }
    }
    let mut pid = 0;
    // SAFETY: 本线程同步借用已连接的服务端句柄，输出为独占且对齐的已初始化 u32，调用结束即释放借用。
    if unsafe { GetNamedPipeClientProcessId(handle, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if pid != process::id() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    verify_client(&client, process::id())?;
    Ok((server, client))
}

pub(super) fn pair(name: [u8; 16]) -> io::Result<(File, Stdio)> {
    let (server, client) = endpoints(name)?;
    Ok((server, client.into()))
}

pub(super) fn inherited(parent_pid: u32) -> io::Result<File> {
    let client = File::from(io::stdout().as_handle().try_clone_to_owned()?);
    verify_client(&client, parent_pid)?;
    Ok(client)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    #[test]
    fn private_pair_is_duplex_and_exclusive() -> io::Result<()> {
        let name = u128::from(process::id()).to_be_bytes();
        let (mut server, mut client) = endpoints(name)?;
        assert_eq!(
            pair(name).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            verify_client(&client, process::id() ^ 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let mut data = [0; HELLO_BYTES];
        server.write_all(&[1; HELLO_BYTES])?;
        client.read_exact(&mut data)?;
        assert_eq!(data, [1; HELLO_BYTES]);
        client.write_all(&[2; HELLO_BYTES])?;
        server.read_exact(&mut data)?;
        assert_eq!(data, [2; HELLO_BYTES]);
        Ok(())
    }
}
