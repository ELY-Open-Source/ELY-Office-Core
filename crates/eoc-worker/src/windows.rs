use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA,
        ERROR_NOT_FOUND, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, HANDLE,
        INVALID_HANDLE_VALUE,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, GetTokenInformation,
        InitializeAcl, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SECURITY_MAX_SID_SIZE, SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TOKEN_QUERY,
        TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_WRITE_DATA,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, WriteFile,
    },
    System::{
        Console::{STD_OUTPUT_HANDLE, SetStdHandle},
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeInfo, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_SERVER_END, PIPE_TYPE_BYTE, PIPE_TYPE_MESSAGE,
            PIPE_WAIT,
        },
        SystemServices::{SE_TOKEN_USER, SECURITY_DESCRIPTOR_REVISION},
        Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken},
    },
};

const PIPE_BYTES: u32 = 64 * 1024;

const CLIENT_ACCESS: u32 = FILE_GENERIC_READ | FILE_WRITE_DATA;
const ACL_BYTES: usize = size_of::<ACL>()
    + std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart)
    + SECURITY_MAX_SID_SIZE as usize;

/// One direction of an overlapped pipe. Clones share the pipe and never share a completion event.
pub(super) struct Channel {
    pipe: Arc<File>,
    done: OwnedHandle,
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: 不传安全属性与名称，手动复位事件初始未触发，本线程同步创建。
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 新建的非空事件句柄有效且独占，所有权只转移一次。
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Waits for one operation, so its buffer and `OVERLAPPED` never outlive the call.
fn complete(
    pipe: &File,
    event: &OwnedHandle,
    start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
) -> io::Result<usize> {
    let mut state = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..OVERLAPPED::default()
    };
    let handle = pipe.as_raw_handle();
    if start(handle, &mut state) == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
    }
    let mut count = 0;
    // SAFETY: 句柄与栈上的 OVERLAPPED 在操作完成前保持有效，等待模式下只在内核释放它们后返回。
    if unsafe { GetOverlappedResult(handle, &state, &mut count, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(count as usize)
}

fn disconnected(error: &io::Error) -> bool {
    [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA]
        .iter()
        .any(|&code| error.raw_os_error() == Some(code as i32))
}

impl Channel {
    pub(super) fn new(pipe: File) -> io::Result<Self> {
        Ok(Self {
            pipe: Arc::new(pipe),
            done: event()?,
        })
    }

    pub(super) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            pipe: Arc::clone(&self.pipe),
            done: event()?,
        })
    }

    /// Ends a write that the other end does not read.
    pub(super) fn cancel(&self) -> io::Result<()> {
        // SAFETY: The pipe handle is open, and a null state names every operation of this process on it.
        if unsafe { CancelIoEx(self.pipe.as_raw_handle(), null()) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                return Err(error);
            }
        }
        Ok(())
    }

    /// Breaks both directions at once. Only the server end may call this.
    pub(super) fn close(&self) -> io::Result<()> {
        // SAFETY: 同步借用存活的服务端管道句柄，未完成的读写由内核以断开错误结束。
        if unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) } == 0 {
            let error = io::Error::last_os_error();
            if !disconnected(&error) {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Read for Channel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        if size == 0 {
            return Ok(0);
        }
        let data = buffer.as_mut_ptr();
        // SAFETY: 独占借用的缓冲至少有 size 字节，complete 等到内核完成写入后才返回。
        let result = complete(&self.pipe, &self.done, |handle, state| unsafe {
            ReadFile(handle, data, size, null_mut(), state)
        });
        match result {
            Err(error) if disconnected(&error) => Ok(0),
            result => result,
        }
    }
}

impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        // SAFETY: 只读借用的数据至少有 size 字节，complete 等到内核读完后才返回。
        let result = complete(&self.pipe, &self.done, |handle, state| unsafe {
            WriteFile(handle, data.as_ptr(), size, null_mut(), state)
        });
        match result {
            Err(error) if disconnected(&error) => Err(io::ErrorKind::BrokenPipe.into()),
            result => result,
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Copies a pipe end into the child and returns the handle value that is valid there.
pub(super) fn grant(child: &OwnedHandle, client: &File) -> io::Result<u64> {
    let mut remote = null_mut();
    // SAFETY: 两个进程句柄与源句柄在同步调用期间有效，输出槽独占且对齐，副本归子进程所有。
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            client.as_raw_handle(),
            child.as_raw_handle(),
            &mut remote,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(remote as usize as u64)
}

/// Takes the pipe end that the parent announced on the private bootstrap stream.
pub(super) fn adopt(handle: u64, parent_pid: u32) -> io::Result<Channel> {
    let value = usize::try_from(handle)
        .ok()
        .filter(|&value| value != 0 && value as HANDLE != INVALID_HANDLE_VALUE)
        .ok_or(io::ErrorKind::PermissionDenied)?;
    // SAFETY: 父进程经只有两端可见的启动流给出刚复制到本进程的句柄，每个值只接管一次。
    let client = unsafe { File::from_raw_handle(value as HANDLE) };
    verify_client(&client, parent_pid)?;
    Channel::new(client)
}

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
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            PIPE_BYTES,
            PIPE_BYTES,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 新建的管道句柄有效且独占，无指针对齐要求，交给唯一的 File 在任意线程关闭。
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Takes the inherited pipe out of the standard output, where a second handle would keep it open.
pub(super) fn take_output() -> io::Result<File> {
    let handle = io::stdout().as_raw_handle();
    // SAFETY: The process owns its standard handle, which no longer names the pipe once it moves to the file.
    unsafe {
        if SetStdHandle(STD_OUTPUT_HANDLE, null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(handle))
    }
}

pub(super) fn verify_client(client: &File, parent_pid: u32) -> io::Result<()> {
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

pub(super) fn endpoints(name: [u8; 16]) -> io::Result<(File, File)> {
    let path = format!(r"\\.\pipe\eoc-{:032x}", u128::from_be_bytes(name));
    let server = server(&path)?;
    let client = File::options()
        .access_mode(CLIENT_ACCESS)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .share_mode(0)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)?;
    let handle = server.as_raw_handle();
    // SAFETY: 两端均由本线程独占并保持有效，complete 在操作结束前保留对齐的 OVERLAPPED。
    let connected = complete(&server, &event()?, |handle, state| unsafe {
        ConnectNamedPipe(handle, state)
    });
    if let Err(error) = connected
        && error.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32)
    {
        return Err(error);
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

pub(super) fn pair(name: [u8; 16]) -> io::Result<(Channel, File)> {
    let (server, client) = endpoints(name)?;
    Ok((Channel::new(server)?, client))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const SAMPLE: usize = 3 * PIPE_BYTES as usize;

    #[test]
    fn private_pair_is_duplex_and_exclusive() -> io::Result<()> {
        let name = u128::from(process::id()).to_be_bytes();
        let (server, client) = endpoints(name)?;
        assert_eq!(
            pair(name).err().map(|error| error.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        assert_eq!(
            verify_client(&client, process::id() ^ 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let (mut server, mut client) = (Channel::new(server)?, Channel::new(client)?);
        let mut data = [0; 93];
        server.write_all(&[1; 93])?;
        client.read_exact(&mut data)?;
        assert_eq!(data, [1; 93]);
        client.write_all(&[2; 93])?;
        server.read_exact(&mut data)?;
        assert_eq!(data, [2; 93]);
        Ok(())
    }

    #[test]
    fn a_blocked_read_does_not_hold_back_writes_and_ends_on_close() -> io::Result<()> {
        let name = (u128::from(process::id()) << 32 | 7).to_be_bytes();
        let (server, client) = endpoints(name)?;
        let (server, mut client) = (Channel::new(server)?, Channel::new(client)?);
        let mut reader = server.try_clone()?;
        let blocked = thread::spawn(move || {
            let mut all = Vec::new();
            reader.read_to_end(&mut all).map(|_| all)
        });
        let mut writer = server.try_clone()?;
        let sender = thread::spawn(move || writer.write_all(&vec![7; SAMPLE]));
        let mut received = vec![0; SAMPLE];
        client.read_exact(&mut received)?;
        assert!(received.iter().all(|&byte| byte == 7));
        sender.join().unwrap()?;
        server.close()?;
        assert!(blocked.join().unwrap()?.is_empty());
        assert_eq!(client.read(&mut [0])?, 0);
        assert_eq!(
            client.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        Ok(())
    }
}
