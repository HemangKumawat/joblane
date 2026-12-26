//! Hard cap before lopdf loads xref/object streams or pdf-extract decodes fonts/CMaps.
//! Those upstream paths allocate internally; timeouts alone do not bound memory.
use crate::browser_install::Result;
pub fn apply() -> Result<()> {
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        let resource = libc::RLIMIT_AS;
        #[cfg(not(target_os = "macos"))]
        let resource = libc::RLIMIT_DATA;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if unsafe { libc::getrlimit(resource, &mut limit) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        #[cfg(not(target_os = "macos"))]
        let cap = 1_073_741_824;
        // xnu refuses an RLIMIT_AS below the current map size (EINVAL), and every process
        // already maps the multi-GiB dyld shared region, so allow 1 GiB of new mappings.
        #[cfg(target_os = "macos")]
        #[allow(deprecated)]
        let cap = unsafe {
            let mut info: libc::mach_task_basic_info = std::mem::zeroed();
            let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
            if libc::task_info(
                libc::mach_task_self(),
                libc::MACH_TASK_BASIC_INFO,
                (&raw mut info).cast(),
                &mut count,
            ) != libc::KERN_SUCCESS
            {
                return Err("Cannot read PDF inspector memory use".into());
            }
            info.virtual_size.saturating_add(1_073_741_824)
        };
        limit.rlim_cur = limit.rlim_cur.min(cap);
        limit.rlim_max = limit.rlim_max.min(cap);
        if unsafe { libc::setrlimit(resource, &limit) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::{JobObjects::*, Threading::GetCurrentProcess},
        };
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.ProcessMemoryLimit = 1_073_741_824;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            let error = std::io::Error::last_os_error();
            CloseHandle(job);
            return Err(error.into());
        }
        // Retain the job handle for this inspector's entire lifetime. OS closes it on exit.
    }
    Ok(())
}
