//! PAM authentication, loaded at runtime.
//!
//! `libpam` is opened with `dlopen` rather than linked so a shell built
//! without PAM headers still starts; the session-lock authority then refuses
//! to lock instead of locking a session it cannot unlock.
//!
//! The PAM service is `mesh-lock` when `/etc/pam.d/mesh-lock` exists and
//! `login` otherwise. A missing service file is reported as unavailable,
//! because PAM would fall back to the `other` stack, which usually denies
//! everything and would strand the user behind the lock.

use super::{AuthOutcome, Authenticator};
use mesh_core_frontend_shell_adapter::SessionSecret;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_AUTH_ERR: c_int = 7;
const PAM_USER_UNKNOWN: c_int = 10;
const PAM_MAXTRIES: c_int = 11;
const PAM_CRED_INSUFFICIENT: c_int = 8;

const SERVICE_CANDIDATES: [&str; 2] = ["mesh-lock", "login"];
const LIBRARY_CANDIDATES: [&CStr; 3] = [
    c"libpam.so.0",
    c"/run/current-system/sw/lib/libpam.so.0",
    c"/usr/lib/libpam.so.0",
];

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConversationFn = unsafe extern "C" fn(
    c_int,
    *mut *const PamMessage,
    *mut *mut PamResponse,
    *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConv {
    conv: ConversationFn,
    appdata_ptr: *mut c_void,
}

type PamStart =
    unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
type PamAuthenticate = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type PamEnd = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

struct PamLibrary {
    start: PamStart,
    authenticate: PamAuthenticate,
    end: PamEnd,
}

// SAFETY: the struct holds plain function pointers into a library that is
// never unloaded.
unsafe impl Send for PamLibrary {}
unsafe impl Sync for PamLibrary {}

fn library() -> Result<&'static PamLibrary, String> {
    static LIBRARY: OnceLock<Result<PamLibrary, String>> = OnceLock::new();
    LIBRARY
        .get_or_init(load_library)
        .as_ref()
        .map_err(Clone::clone)
}

fn load_library() -> Result<PamLibrary, String> {
    let handle = LIBRARY_CANDIDATES
        .iter()
        // SAFETY: dlopen takes a NUL-terminated path; the handle is leaked on
        // purpose so the function pointers below stay valid.
        .map(|path| unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) })
        .find(|handle| !handle.is_null())
        .ok_or_else(|| "libpam could not be loaded".to_string())?;
    let symbol = |name: &CStr| {
        // SAFETY: `handle` is a live dlopen handle and `name` is NUL-terminated.
        let pointer = unsafe { libc::dlsym(handle, name.as_ptr()) };
        if pointer.is_null() {
            Err(format!("libpam has no {}", name.to_string_lossy()))
        } else {
            Ok(pointer)
        }
    };
    // SAFETY: the symbols have these C signatures in every Linux-PAM release.
    unsafe {
        Ok(PamLibrary {
            start: std::mem::transmute::<*mut c_void, PamStart>(symbol(c"pam_start")?),
            authenticate: std::mem::transmute::<*mut c_void, PamAuthenticate>(symbol(
                c"pam_authenticate",
            )?),
            end: std::mem::transmute::<*mut c_void, PamEnd>(symbol(c"pam_end")?),
        })
    }
}

fn service() -> Result<&'static str, String> {
    SERVICE_CANDIDATES
        .into_iter()
        .find(|service| Path::new("/etc/pam.d").join(service).is_file())
        .ok_or_else(|| {
            "no PAM service for the lock screen: create /etc/pam.d/mesh-lock \
             (NixOS: security.pam.services.mesh-lock = {};)"
                .to_string()
        })
}

#[derive(Debug, Default)]
pub(in crate::shell) struct PamAuthenticator;

impl Authenticator for PamAuthenticator {
    fn availability(&self) -> Result<(), String> {
        library()?;
        service()?;
        Ok(())
    }

    fn authenticate(&self, user: &str, secret: &SessionSecret) -> AuthOutcome {
        // PAM asks for a missing user name, and the conversation would answer
        // that prompt with the secret.
        if user.is_empty() {
            return AuthOutcome::Error("the session's user is unknown".into());
        }
        let library = match library() {
            Ok(library) => library,
            Err(reason) => return AuthOutcome::Error(reason),
        };
        let service = match service() {
            Ok(service) => service,
            Err(reason) => return AuthOutcome::Error(reason),
        };
        let (Ok(service), Ok(user)) = (CString::new(service), CString::new(user)) else {
            return AuthOutcome::Error("invalid PAM service or user name".into());
        };
        // PAM only ever receives NUL-terminated copies made by the
        // conversation; the secret itself stays in its zeroing owner.
        let context = ConversationContext {
            secret: secret.as_bytes(),
        };
        let conversation = PamConv {
            conv: answer_prompts,
            appdata_ptr: (&context as *const ConversationContext).cast_mut().cast(),
        };
        let mut handle: *mut c_void = std::ptr::null_mut();
        // SAFETY: all pointers are valid for the duration of the PAM
        // transaction, which ends with pam_end before they go out of scope.
        let status = unsafe {
            let started =
                (library.start)(service.as_ptr(), user.as_ptr(), &conversation, &mut handle);
            if started != PAM_SUCCESS || handle.is_null() {
                return AuthOutcome::Error(format!("pam_start failed ({started})"));
            }
            let status = (library.authenticate)(handle, 0);
            (library.end)(handle, status);
            status
        };
        match status {
            PAM_SUCCESS => AuthOutcome::Success,
            PAM_AUTH_ERR | PAM_USER_UNKNOWN | PAM_MAXTRIES | PAM_CRED_INSUFFICIENT => {
                AuthOutcome::Failure
            }
            other => AuthOutcome::Error(format!("pam_authenticate failed ({other})")),
        }
    }
}

struct ConversationContext<'a> {
    secret: &'a [u8],
}

/// Answer every password prompt with the secret, as other lockers do; PAM
/// frees each response with `free`, so the copies are `malloc`ed.
unsafe extern "C" fn answer_prompts(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    if count <= 0 || messages.is_null() || responses.is_null() || appdata.is_null() {
        return PAM_CONV_ERR;
    }
    let count = count as usize;
    // SAFETY: PAM passes the context pointer installed by `authenticate`,
    // which outlives the transaction.
    let context = unsafe { &*(appdata as *const ConversationContext) };
    // SAFETY: calloc returns zeroed memory or null; PAM takes ownership.
    let replies =
        unsafe { libc::calloc(count, std::mem::size_of::<PamResponse>()) } as *mut PamResponse;
    if replies.is_null() {
        return PAM_BUF_ERR;
    }
    for index in 0..count {
        // SAFETY: Linux-PAM passes an array of `count` message pointers.
        let message = unsafe { *messages.add(index) };
        if message.is_null() {
            continue;
        }
        // SAFETY: non-null message pointers are valid for this call.
        let style = unsafe { (*message).msg_style };
        if style != PAM_PROMPT_ECHO_OFF && style != PAM_PROMPT_ECHO_ON {
            continue;
        }
        let length = context.secret.len();
        // SAFETY: malloc'd buffer of length + 1 bytes, filled and terminated.
        let copy = unsafe { libc::malloc(length + 1) } as *mut u8;
        if copy.is_null() {
            free_replies(replies, index);
            return PAM_BUF_ERR;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(context.secret.as_ptr(), copy, length);
            *copy.add(length) = 0;
            (*replies.add(index)).resp = copy.cast();
        }
    }
    // SAFETY: `responses` is a valid out-pointer supplied by PAM.
    unsafe { *responses = replies };
    PAM_SUCCESS
}

/// Wipe and free the answers written so far after an allocation failure.
fn free_replies(replies: *mut PamResponse, written: usize) {
    for index in 0..written {
        // SAFETY: entries before `written` were filled by `answer_prompts`.
        unsafe {
            let reply = (*replies.add(index)).resp;
            if !reply.is_null() {
                let length = libc::strlen(reply);
                for offset in 0..length {
                    std::ptr::write_volatile(reply.add(offset), 0);
                }
                libc::free(reply.cast());
            }
        }
    }
    // SAFETY: `replies` came from calloc above.
    unsafe { libc::free(replies.cast()) };
}
