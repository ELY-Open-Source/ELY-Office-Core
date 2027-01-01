use std::io;
use std::marker::PhantomData;

#[cfg(target_os = "macos")]
use libc::qos_class_t::{QOS_CLASS_BACKGROUND, QOS_CLASS_UNSPECIFIED};
#[cfg(windows)]
use windows_sys::Win32::System::{
    Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_LOWEST},
    WindowsProgramming::THREAD_PRIORITY_ERROR_RETURN,
};

// The saved priority belongs to the thread that entered, so the guard is neither Send nor Sync.
type CallingThread = PhantomData<*const ()>;

#[cfg(any(target_os = "linux", windows))]
pub(super) struct Background(i32, CallingThread);

#[cfg(target_os = "macos")]
pub(super) struct Background(libc::qos_class_t, i32, CallingThread);

#[cfg(target_os = "linux")]
impl Background {
    fn current() -> io::Result<i32> {
        // SAFETY: PID 0 只查询调用线程，参数与返回值均为初始化的整数，无指针或跨线程借用。
        let policy = unsafe { libc::sched_getscheduler(0) };
        if policy < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(policy)
    }

    fn set(policy: i32) -> io::Result<()> {
        let params = libc::sched_param { sched_priority: 0 };
        // SAFETY: PID 0 只设置调用线程，对齐且完整初始化的调度参数在同步调用期间只读，不保留指针。
        if unsafe { libc::sched_setscheduler(0, policy, &params) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn enter() -> io::Result<Self> {
        let original = Self::current()?;
        match original & !libc::SCHED_RESET_ON_FORK {
            libc::SCHED_OTHER => {
                Self::set(libc::SCHED_BATCH | (original & libc::SCHED_RESET_ON_FORK))?
            }
            libc::SCHED_BATCH | libc::SCHED_IDLE => {}
            _ => return Err(io::ErrorKind::Unsupported.into()),
        }
        Ok(Self(original, PhantomData))
    }

    pub(super) fn restore(&self) -> io::Result<()> {
        if self.0 & !libc::SCHED_RESET_ON_FORK == libc::SCHED_OTHER {
            Self::set(self.0)?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
impl Background {
    fn current() -> io::Result<(libc::qos_class_t, i32)> {
        let mut class = QOS_CLASS_UNSPECIFIED;
        let mut relative = 0;
        // SAFETY: 当前线程在同步查询期间存活，两个已初始化且对齐的独占输出槽互不重叠，返回后不保留指针。
        let error = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        Ok((class, relative))
    }

    fn set(class: libc::qos_class_t, relative: i32) -> io::Result<()> {
        // SAFETY: 仅在调用线程同步设置有效的 QoS 与相对优先级，参数按值传递，无指针或跨线程借用。
        let error = unsafe { libc::pthread_set_qos_class_self_np(class, relative) };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        Ok(())
    }

    pub(super) fn enter() -> io::Result<Self> {
        let (class, relative) = Self::current()?;
        match class {
            QOS_CLASS_UNSPECIFIED => return Err(io::ErrorKind::Unsupported.into()),
            QOS_CLASS_BACKGROUND => {}
            _ => Self::set(QOS_CLASS_BACKGROUND, 0)?,
        }
        Ok(Self(class, relative, PhantomData))
    }

    pub(super) fn restore(&self) -> io::Result<()> {
        if !matches!(self.0, QOS_CLASS_BACKGROUND) {
            Self::set(self.0, self.1)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Background {
    fn current() -> io::Result<i32> {
        // SAFETY: 当前线程伪句柄仅供本线程同步查询，不解引用、不持有、不关闭，结果为初始化整数。
        let value = unsafe { GetThreadPriority(GetCurrentThread()) };
        if value == THREAD_PRIORITY_ERROR_RETURN as i32 {
            return Err(io::Error::last_os_error());
        }
        Ok(value)
    }

    fn set(value: i32) -> io::Result<()> {
        // SAFETY: 当前线程伪句柄只在本线程同步使用，无指针对齐或别名要求，优先级按值传递。
        if unsafe { SetThreadPriority(GetCurrentThread(), value) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn enter() -> io::Result<Self> {
        let original = Self::current()?;
        if original > THREAD_PRIORITY_LOWEST {
            Self::set(THREAD_PRIORITY_LOWEST)?;
        }
        Ok(Self(original, PhantomData))
    }

    pub(super) fn restore(&self) -> io::Result<()> {
        if self.0 > THREAD_PRIORITY_LOWEST {
            Self::set(self.0)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn background_lowers_and_restores_only_the_calling_thread() -> io::Result<()> {
    std::thread::spawn(|| -> io::Result<()> {
        let before = Background::current()?;
        let background = Background::enter()?;
        let during = Background::current()?;
        background.restore()?;
        let after = Background::current()?;
        #[cfg(target_os = "linux")]
        {
            assert_eq!(during & !libc::SCHED_RESET_ON_FORK, libc::SCHED_BATCH);
            assert_eq!(
                during & libc::SCHED_RESET_ON_FORK,
                before & libc::SCHED_RESET_ON_FORK
            );
            assert_eq!(after, before);
        }
        #[cfg(target_os = "macos")]
        {
            assert!(matches!(during.0, QOS_CLASS_BACKGROUND));
            assert_eq!((after.0 as u32, after.1), (before.0 as u32, before.1));
        }
        #[cfg(windows)]
        {
            assert_eq!(during, THREAD_PRIORITY_LOWEST);
            assert_eq!(after, before);
        }
        Ok(())
    })
    .join()
    .unwrap()
}
