// SPDX-License-Identifier: GPL-3.0-or-later
//! Native macOS Bonjour (DNS-SD) discovery via `libSystem.dylib` (`dns_sd.h`).
//!
//! macOS 15+ enforces Local Network Privacy (TN3179): apps that speak raw
//! multicast UDP 5353 bypass `mDNSResponder`, never trigger the
//! `NSBonjourServices` authorization prompt cleanly, and silently lose
//! multicast packets when unauthorized. Using the system's DNS-SD API
//! registers and browses through `mDNSResponder` (honoring `Info.plist`'s
//! `NSBonjourServices` and `NSLocalNetworkUsageDescription`) and reports
//! `kDNSServiceErr_PolicyDenied` (-65570) explicitly when Local Network access
//! is blocked.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{
    Found, GameInfo, LISTED_MOST, MAX_ADDRS_PER_GAME, MdnsError, SERVICE_REGTYPE,
    decode_txt_record, encode_txt_record, game_info_from_props, is_dns_sd_policy_denied,
    parse_bsd_sockaddr, rand_tag, rank_discovered_addrs, sanitize,
};
use crate::tls::Fingerprint;

type DNSServiceRef = *mut c_void;
type DNSRecordRef = *mut c_void;
type DNSServiceFlags = u32;
type DNSServiceErrorType = i32;
type DNSServiceProtocol = u32;

const K_DNS_SERVICE_ERR_NO_ERROR: DNSServiceErrorType = 0;
const K_DNS_SERVICE_FLAGS_ADD: DNSServiceFlags = 0x2;
const K_DNS_SERVICE_FLAGS_SHARE_CONNECTION: DNSServiceFlags = 0x4000;
const K_DNS_SERVICE_INTERFACE_INDEX_ANY: u32 = 0;
const K_DNS_SERVICE_PROTOCOL_IPV4: DNSServiceProtocol = 0x01;
const K_DNS_SERVICE_PROTOCOL_IPV6: DNSServiceProtocol = 0x02;

const MAX_ADVERT_RETRIES: u8 = 5;
const ADVERT_RETRY_DELAY: Duration = Duration::from_secs(3);

const POLLIN: i16 = 0x0001;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;
const POLLNVAL: i16 = 0x0020;

#[repr(C)]
#[allow(dead_code)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[allow(dead_code)]
struct SockAddr {
    sa_len: u8,
    sa_family: u8,
    sa_data: [u8; 14],
}

type DNSServiceRegisterReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    error_code: DNSServiceErrorType,
    name: *const c_char,
    regtype: *const c_char,
    domain: *const c_char,
    context: *mut c_void,
);

type DNSServiceBrowseReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
);

type DNSServiceResolveReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    fullname: *const c_char,
    hosttarget: *const c_char,
    port: u16,
    txt_len: u16,
    txt_record: *const u8,
    context: *mut c_void,
);

type DNSServiceGetAddrInfoReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    hostname: *const c_char,
    address: *const SockAddr,
    ttl: u32,
    context: *mut c_void,
);

#[link(name = "System")]
unsafe extern "C" {
    fn DNSServiceCreateConnection(sd_ref: *mut DNSServiceRef) -> DNSServiceErrorType;
    fn DNSServiceRegister(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port: u16,
        txt_len: u16,
        txt_record: *const c_void,
        call_back: Option<DNSServiceRegisterReply>,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceUpdateRecord(
        sd_ref: DNSServiceRef,
        record_ref: DNSRecordRef,
        flags: DNSServiceFlags,
        rdlen: u16,
        rdata: *const c_void,
        ttl: u32,
    ) -> DNSServiceErrorType;
    fn DNSServiceBrowse(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        regtype: *const c_char,
        domain: *const c_char,
        call_back: DNSServiceBrowseReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceResolve(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        call_back: DNSServiceResolveReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceGetAddrInfo(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        protocol: DNSServiceProtocol,
        hostname: *const c_char,
        call_back: DNSServiceGetAddrInfoReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceRefSockFD(sd_ref: DNSServiceRef) -> c_int;
    fn DNSServiceProcessResult(sd_ref: DNSServiceRef) -> DNSServiceErrorType;
    fn DNSServiceRefDeallocate(sd_ref: DNSServiceRef);
    fn poll(fds: *mut PollFd, nfds: u32, timeout: c_int) -> c_int;
}

unsafe fn cstr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` is a valid NUL-terminated C string for
    // the duration of the DNS-SD callback.
    Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned(),
    )
}

enum PollOutcome {
    Idle,
    Processed,
    Error(DNSServiceErrorType),
    Dead,
}

fn poll_sd_ref(sd_ref: DNSServiceRef, timeout_ms: c_int) -> PollOutcome {
    // SAFETY: `sd_ref` is an active DNSServiceRef owned exclusively by this thread.
    let fd = unsafe { DNSServiceRefSockFD(sd_ref) };
    if fd < 0 {
        return PollOutcome::Dead;
    }
    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` is a valid single-element PollFd array.
    let rc = unsafe { poll(&mut pfd, 1, timeout_ms) };
    if rc <= 0 {
        return PollOutcome::Idle;
    }
    if (pfd.revents & POLLIN) != 0 {
        // SAFETY: `sd_ref` is active and ready to read.
        let err = unsafe { DNSServiceProcessResult(sd_ref) };
        if err != K_DNS_SERVICE_ERR_NO_ERROR {
            return PollOutcome::Error(err);
        }
        return PollOutcome::Processed;
    }
    if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0 {
        return PollOutcome::Dead;
    }
    PollOutcome::Idle
}

// ---------- Advert ----------

enum AdvertCmd {
    SetOpen(u16),
    Stop,
}

struct RegisterState {
    policy_denied: bool,
    failed: bool,
}

unsafe extern "C" fn register_reply(
    _sd_ref: DNSServiceRef,
    _flags: DNSServiceFlags,
    error_code: DNSServiceErrorType,
    _name: *const c_char,
    _regtype: *const c_char,
    _domain: *const c_char,
    context: *mut c_void,
) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the raw pointer allocated via `Box::into_raw` on the
    // advert thread, accessed exclusively on that thread while `DNSServiceProcessResult`
    // is running, and freed only after every registered `DNSServiceRef` is deallocated.
    let state = unsafe { &mut *context.cast::<RegisterState>() };
    if is_dns_sd_policy_denied(error_code) {
        state.policy_denied = true;
    } else if error_code != K_DNS_SERVICE_ERR_NO_ERROR {
        state.failed = true;
    } else {
        state.policy_denied = false;
        state.failed = false;
    }
}

fn register_service(
    info: &GameInfo,
    port: u16,
    state_ptr: *mut RegisterState,
) -> Result<DNSServiceRef, MdnsError> {
    let tag = rand_tag();
    let instance = format!("{} {:04x}", sanitize(&info.name), tag & 0xffff);
    let c_name = CString::new(instance).map_err(|e| MdnsError::Other(e.to_string()))?;
    let c_type = CString::new(SERVICE_REGTYPE).map_err(|e| MdnsError::Other(e.to_string()))?;
    let txt = encode_txt_record(info);
    let txt_len = u16::try_from(txt.len()).unwrap_or(u16::MAX);
    let mut sd_ref: DNSServiceRef = ptr::null_mut();
    // SAFETY: All C pointers are valid for the duration of the call; `state_ptr`
    // stays allocated on the advert thread until after `DNSServiceRefDeallocate`.
    let err = unsafe {
        DNSServiceRegister(
            &mut sd_ref,
            0,
            K_DNS_SERVICE_INTERFACE_INDEX_ANY,
            c_name.as_ptr(),
            c_type.as_ptr(),
            ptr::null(),
            ptr::null(),
            port.to_be(),
            txt_len,
            txt.as_ptr().cast(),
            Some(register_reply),
            state_ptr.cast(),
        )
    };
    if err != K_DNS_SERVICE_ERR_NO_ERROR {
        if is_dns_sd_policy_denied(err) {
            return Err(MdnsError::PolicyDenied);
        }
        return Err(MdnsError::Other(format!("DNSServiceRegister error {err}")));
    }
    if sd_ref.is_null() {
        return Err(MdnsError::Other("DNSServiceRegister returned null".into()));
    }
    Ok(sd_ref)
}

pub(super) struct MdnsAdvert {
    cmd: mpsc::Sender<AdvertCmd>,
    policy_denied: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MdnsAdvert {
    pub(super) fn start(info: &GameInfo, port: u16) -> Result<MdnsAdvert, MdnsError> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), MdnsError>>();
        let policy_denied = Arc::new(AtomicBool::new(false));
        let denied_t = policy_denied.clone();
        let mut info = info.clone();

        let thread = std::thread::Builder::new()
            .name("bonjour-adv".into())
            .spawn(move || {
                let state_ptr = Box::into_raw(Box::new(RegisterState {
                    policy_denied: false,
                    failed: false,
                }));
                let mut sd_ref: Option<DNSServiceRef> = if info.free > 0 {
                    match register_service(&info, port, state_ptr) {
                        Ok(r) => {
                            let _ = ready_tx.send(Ok(()));
                            Some(r)
                        }
                        Err(e) => {
                            if matches!(e, MdnsError::PolicyDenied) {
                                denied_t.store(true, Ordering::Relaxed);
                            }
                            let _ = ready_tx.send(Err(e));
                            // SAFETY: No `DNSServiceRef` was created; free `state_ptr`.
                            unsafe { drop(Box::from_raw(state_ptr)) };
                            return;
                        }
                    }
                } else {
                    let _ = ready_tx.send(Ok(()));
                    None
                };

                let mut retry_at: Option<Instant> = None;
                let mut retry_count: u8 = 0;

                loop {
                    let mut stop = false;
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            AdvertCmd::Stop => {
                                stop = true;
                                break;
                            }
                            AdvertCmd::SetOpen(open) => {
                                retry_at = None;
                                retry_count = 0;
                                if open == 0 {
                                    if let Some(r) = sd_ref.take() {
                                        // SAFETY: Owned exclusively by this thread.
                                        unsafe { DNSServiceRefDeallocate(r) };
                                    }
                                    info.free = 0;
                                } else {
                                    info.free = open;
                                    if let Some(r) = sd_ref {
                                        let txt = encode_txt_record(&info);
                                        let txt_len = u16::try_from(txt.len()).unwrap_or(u16::MAX);
                                        // SAFETY: Updating the primary TXT record (`record_ref = null`)
                                        // on an active registered service.
                                        let err = unsafe {
                                            DNSServiceUpdateRecord(
                                                r,
                                                ptr::null_mut(),
                                                0,
                                                txt_len,
                                                txt.as_ptr().cast(),
                                                0,
                                            )
                                        };
                                        if is_dns_sd_policy_denied(err) {
                                            denied_t.store(true, Ordering::Relaxed);
                                        }
                                    } else {
                                        match register_service(&info, port, state_ptr) {
                                            Ok(r) => {
                                                denied_t.store(false, Ordering::Relaxed);
                                                sd_ref = Some(r);
                                            }
                                            Err(MdnsError::PolicyDenied) => {
                                                denied_t.store(true, Ordering::Relaxed);
                                            }
                                            Err(MdnsError::Other(_)) => {
                                                retry_at =
                                                    Some(Instant::now() + ADVERT_RETRY_DELAY);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if stop {
                        break;
                    }
                    if let Some(r) = sd_ref {
                        match poll_sd_ref(r, 100) {
                            PollOutcome::Idle => {}
                            PollOutcome::Processed => {
                                // SAFETY: Exclusive access on this thread outside `DNSServiceProcessResult`.
                                let (denied, failed) = unsafe {
                                    let st = &mut *state_ptr;
                                    let failed = st.failed;
                                    st.failed = false;
                                    (st.policy_denied, failed)
                                };
                                denied_t.store(denied, Ordering::Relaxed);
                                if failed {
                                    // SAFETY: Deallocated strictly after callback returns.
                                    unsafe { DNSServiceRefDeallocate(r) };
                                    sd_ref = None;
                                    if info.free > 0 && !denied && retry_count < MAX_ADVERT_RETRIES
                                    {
                                        retry_at = Some(Instant::now() + ADVERT_RETRY_DELAY);
                                    }
                                } else if !denied {
                                    retry_count = 0;
                                    retry_at = None;
                                }
                            }
                            PollOutcome::Error(err) => {
                                let denied = is_dns_sd_policy_denied(err);
                                if denied {
                                    denied_t.store(true, Ordering::Relaxed);
                                }
                                // SAFETY: Connection errored; release before looping.
                                unsafe { DNSServiceRefDeallocate(r) };
                                sd_ref = None;
                                if info.free > 0 && !denied && retry_count < MAX_ADVERT_RETRIES {
                                    retry_at = Some(Instant::now() + ADVERT_RETRY_DELAY);
                                }
                            }
                            PollOutcome::Dead => {
                                // SAFETY: Socket closed; release before looping.
                                unsafe { DNSServiceRefDeallocate(r) };
                                sd_ref = None;
                                if info.free > 0 && retry_count < MAX_ADVERT_RETRIES {
                                    retry_at = Some(Instant::now() + ADVERT_RETRY_DELAY);
                                }
                            }
                        }
                    } else {
                        match cmd_rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(AdvertCmd::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                break;
                            }
                            Ok(AdvertCmd::SetOpen(open)) => {
                                info.free = open;
                                retry_at = None;
                                retry_count = 0;
                                if open > 0 {
                                    match register_service(&info, port, state_ptr) {
                                        Ok(r) => {
                                            denied_t.store(false, Ordering::Relaxed);
                                            sd_ref = Some(r);
                                        }
                                        Err(MdnsError::PolicyDenied) => {
                                            denied_t.store(true, Ordering::Relaxed);
                                        }
                                        Err(MdnsError::Other(_)) => {
                                            retry_at = Some(Instant::now() + ADVERT_RETRY_DELAY);
                                        }
                                    }
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if info.free > 0
                                    && retry_at.is_some_and(|t| Instant::now() >= t)
                                    && retry_count < MAX_ADVERT_RETRIES
                                {
                                    retry_count += 1;
                                    match register_service(&info, port, state_ptr) {
                                        Ok(r) => {
                                            denied_t.store(false, Ordering::Relaxed);
                                            sd_ref = Some(r);
                                            retry_at = None;
                                        }
                                        Err(MdnsError::PolicyDenied) => {
                                            denied_t.store(true, Ordering::Relaxed);
                                            retry_at = None;
                                        }
                                        Err(MdnsError::Other(_)) => {
                                            retry_at = (retry_count < MAX_ADVERT_RETRIES)
                                                .then(|| Instant::now() + ADVERT_RETRY_DELAY);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(r) = sd_ref.take() {
                    // SAFETY: Deallocate before freeing `state_ptr`.
                    unsafe { DNSServiceRefDeallocate(r) };
                }
                // SAFETY: Every `DNSServiceRef` referencing `state_ptr` has been deallocated.
                unsafe { drop(Box::from_raw(state_ptr)) };
            })
            .map_err(|e| MdnsError::Other(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(MdnsAdvert {
                cmd: cmd_tx,
                policy_denied,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(MdnsError::Other(
                    "Bonjour advert thread exited early".into(),
                ))
            }
        }
    }

    pub(super) fn set_open(&mut self, open: u16) {
        let _ = self.cmd.send(AdvertCmd::SetOpen(open));
    }

    pub(super) fn permission_blocked(&self) -> bool {
        self.policy_denied.load(Ordering::Relaxed)
    }
}

impl Drop for MdnsAdvert {
    fn drop(&mut self) {
        let _ = self.cmd.send(AdvertCmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------- Browser ----------

enum BrowserCmd {
    Refresh,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct ServiceKey {
    name: String,
    regtype: String,
    domain: String,
    iface: u32,
}

enum PendingAction {
    Add(ServiceKey),
    Remove(ServiceKey),
    Resolved {
        key: ServiceKey,
        iface: u32,
        hosttarget: String,
        port: u16,
        info: GameInfo,
    },
    AddrUpdate {
        key: ServiceKey,
        addr_gen: u64,
        ip: IpAddr,
        add: bool,
    },
}

struct OpCtx {
    state: *mut BrowseState,
    key: ServiceKey,
    addr_gen: u64,
}

struct ChildOp {
    sd_ref: DNSServiceRef,
    ctx: *mut OpCtx,
}

impl ChildOp {
    fn deallocate(self) {
        // SAFETY: Always deallocate the `DNSServiceRef` BEFORE freeing `ctx`.
        unsafe {
            DNSServiceRefDeallocate(self.sd_ref);
            drop(Box::from_raw(self.ctx));
        }
    }
}

struct ResolvedEntry {
    info: GameInfo,
    hosttarget: String,
    iface: u32,
    port: u16,
    addr_gen: u64,
    ips: HashSet<IpAddr>,
}

struct BrowseState {
    pending: Vec<PendingAction>,
    policy_denied: bool,
    dirty: bool,
}

struct SharedBrowserData {
    entries: BTreeMap<ServiceKey, (GameInfo, u16, Vec<IpAddr>)>,
    removed_fps: Vec<Fingerprint>,
}

unsafe extern "C" fn browse_reply(
    _sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the raw `BrowseState` pointer owned by the browser
    // thread and freed only after the entire `BrowserSession` is closed.
    let state = unsafe { &mut *context.cast::<BrowseState>() };
    if is_dns_sd_policy_denied(error_code) {
        state.policy_denied = true;
        return;
    }
    if error_code != K_DNS_SERVICE_ERR_NO_ERROR {
        return;
    }
    // SAFETY: Valid C strings during callback.
    let (Some(name), Some(regtype), Some(domain)) = (
        unsafe { cstr_to_string(service_name) },
        unsafe { cstr_to_string(regtype) },
        unsafe { cstr_to_string(reply_domain) },
    ) else {
        return;
    };
    let key = ServiceKey {
        name,
        regtype,
        domain,
        iface: interface_index,
    };
    if (flags & K_DNS_SERVICE_FLAGS_ADD) != 0 {
        state.pending.push(PendingAction::Add(key));
    } else {
        state.pending.push(PendingAction::Remove(key));
    }
}

unsafe extern "C" fn resolve_reply(
    _sd_ref: DNSServiceRef,
    _flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    fullname: *const c_char,
    hosttarget: *const c_char,
    port: u16,
    txt_len: u16,
    txt_record: *const u8,
    context: *mut c_void,
) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the raw `OpCtx` pointer kept alive until after its
    // child `DNSServiceRef` is deallocated.
    let ctx = unsafe { &*context.cast::<OpCtx>() };
    let state = unsafe { &mut *ctx.state };
    if is_dns_sd_policy_denied(error_code) {
        state.policy_denied = true;
        return;
    }
    if error_code != K_DNS_SERVICE_ERR_NO_ERROR {
        return;
    }
    let (Some(fullname), Some(hosttarget)) = (unsafe { cstr_to_string(fullname) }, unsafe {
        cstr_to_string(hosttarget)
    }) else {
        return;
    };
    let txt = if txt_record.is_null() || txt_len == 0 {
        &[][..]
    } else {
        // SAFETY: `txt_record` is valid for `txt_len` bytes during callback.
        unsafe { std::slice::from_raw_parts(txt_record, usize::from(txt_len)) }
    };
    let props = decode_txt_record(txt);
    let info = game_info_from_props(&props, &fullname);
    state.pending.push(PendingAction::Resolved {
        key: ctx.key.clone(),
        iface: interface_index,
        hosttarget,
        port: u16::from_be(port),
        info,
    });
}

unsafe extern "C" fn get_addr_info_reply(
    _sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    _interface_index: u32,
    error_code: DNSServiceErrorType,
    _hostname: *const c_char,
    address: *const SockAddr,
    _ttl: u32,
    context: *mut c_void,
) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the raw `OpCtx` pointer kept alive until after its
    // child `DNSServiceRef` is deallocated.
    let ctx = unsafe { &*context.cast::<OpCtx>() };
    let state = unsafe { &mut *ctx.state };
    if is_dns_sd_policy_denied(error_code) {
        state.policy_denied = true;
        return;
    }
    if error_code != K_DNS_SERVICE_ERR_NO_ERROR || address.is_null() {
        return;
    }
    // SAFETY: `address` is a valid BSD `sockaddr` whose `sa_len` gives its size.
    let (sa_len, sa_family) = unsafe { ((*address).sa_len, (*address).sa_family) };
    if usize::from(sa_len) < 2 {
        return;
    }
    // SAFETY: `address` points to at least `sa_len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(address.cast::<u8>(), usize::from(sa_len)) };
    if let Some(ip) = parse_bsd_sockaddr(sa_family, bytes) {
        state.pending.push(PendingAction::AddrUpdate {
            key: ctx.key.clone(),
            addr_gen: ctx.addr_gen,
            ip,
            add: (flags & K_DNS_SERVICE_FLAGS_ADD) != 0,
        });
    }
}

struct BrowserSession {
    main_ref: DNSServiceRef,
    browse_ref: Option<DNSServiceRef>,
    resolves: HashMap<ServiceKey, ChildOp>,
    addrs: HashMap<ServiceKey, ChildOp>,
    entries: BTreeMap<ServiceKey, ResolvedEntry>,
    next_addr_gen: u64,
}

impl BrowserSession {
    fn open(state_ptr: *mut BrowseState) -> Result<Self, MdnsError> {
        let mut main_ref: DNSServiceRef = ptr::null_mut();
        // SAFETY: Initializes a new shared DNS-SD connection.
        let err = unsafe { DNSServiceCreateConnection(&mut main_ref) };
        if err != K_DNS_SERVICE_ERR_NO_ERROR {
            if is_dns_sd_policy_denied(err) {
                return Err(MdnsError::PolicyDenied);
            }
            return Err(MdnsError::Other(format!(
                "DNSServiceCreateConnection error {err}"
            )));
        }
        if main_ref.is_null() {
            return Err(MdnsError::Other(
                "DNSServiceCreateConnection returned null".into(),
            ));
        }
        let mut session = Self {
            main_ref,
            browse_ref: None,
            resolves: HashMap::new(),
            addrs: HashMap::new(),
            entries: BTreeMap::new(),
            next_addr_gen: 0,
        };
        if let Err(e) = session.start_browse(state_ptr) {
            session.close();
            return Err(e);
        }
        Ok(session)
    }

    fn start_browse(&mut self, state_ptr: *mut BrowseState) -> Result<(), MdnsError> {
        self.clear_children();
        let c_type = CString::new(SERVICE_REGTYPE).map_err(|e| MdnsError::Other(e.to_string()))?;
        let mut child = self.main_ref;
        // SAFETY: `child` is initialized to `self.main_ref` as required by
        // `kDNSServiceFlagsShareConnection`; `state_ptr` outlives this session.
        let err = unsafe {
            DNSServiceBrowse(
                &mut child,
                K_DNS_SERVICE_FLAGS_SHARE_CONNECTION,
                K_DNS_SERVICE_INTERFACE_INDEX_ANY,
                c_type.as_ptr(),
                ptr::null(),
                browse_reply,
                state_ptr.cast(),
            )
        };
        if err != K_DNS_SERVICE_ERR_NO_ERROR {
            if is_dns_sd_policy_denied(err) {
                return Err(MdnsError::PolicyDenied);
            }
            return Err(MdnsError::Other(format!("DNSServiceBrowse error {err}")));
        }
        self.browse_ref = Some(child);
        Ok(())
    }

    fn clear_children(&mut self) {
        for (_, op) in self.addrs.drain() {
            op.deallocate();
        }
        for (_, op) in self.resolves.drain() {
            op.deallocate();
        }
        if let Some(r) = self.browse_ref.take() {
            // SAFETY: Child ref deallocated before `main_ref`.
            unsafe { DNSServiceRefDeallocate(r) };
        }
        self.entries.clear();
    }

    fn close(mut self) {
        self.clear_children();
        if !self.main_ref.is_null() {
            // SAFETY: All child refs have already been deallocated.
            unsafe { DNSServiceRefDeallocate(self.main_ref) };
            self.main_ref = ptr::null_mut();
        }
    }

    fn apply_actions(
        &mut self,
        state_ptr: *mut BrowseState,
        shared: &Mutex<SharedBrowserData>,
    ) -> bool {
        // SAFETY: Exclusive access on the browser thread outside `DNSServiceProcessResult`.
        let (actions, mut dirty, mut policy_denied) = unsafe {
            let st = &mut *state_ptr;
            let actions = std::mem::take(&mut st.pending);
            let dirty = st.dirty;
            st.dirty = false;
            (actions, dirty, st.policy_denied)
        };
        let mut removed_fps = Vec::new();
        for action in actions {
            match action {
                PendingAction::Add(key) => {
                    if self.resolves.contains_key(&key) || self.resolves.len() >= LISTED_MOST {
                        continue;
                    }
                    let (Ok(c_name), Ok(c_type), Ok(c_dom)) = (
                        CString::new(key.name.as_str()),
                        CString::new(key.regtype.as_str()),
                        CString::new(key.domain.as_str()),
                    ) else {
                        continue;
                    };
                    let ctx_ptr = Box::into_raw(Box::new(OpCtx {
                        state: state_ptr,
                        key: key.clone(),
                        addr_gen: 0,
                    }));
                    let mut child = self.main_ref;
                    // SAFETY: Shared child op; `ctx_ptr` is freed by `ChildOp::deallocate`
                    // strictly after `DNSServiceRefDeallocate(child)`.
                    let err = unsafe {
                        DNSServiceResolve(
                            &mut child,
                            K_DNS_SERVICE_FLAGS_SHARE_CONNECTION,
                            key.iface,
                            c_name.as_ptr(),
                            c_type.as_ptr(),
                            c_dom.as_ptr(),
                            resolve_reply,
                            ctx_ptr.cast(),
                        )
                    };
                    if err == K_DNS_SERVICE_ERR_NO_ERROR && !child.is_null() {
                        self.resolves.insert(
                            key,
                            ChildOp {
                                sd_ref: child,
                                ctx: ctx_ptr,
                            },
                        );
                    } else {
                        // SAFETY: Call failed so `child` was not registered.
                        unsafe { drop(Box::from_raw(ctx_ptr)) };
                        if is_dns_sd_policy_denied(err) {
                            policy_denied = true;
                        }
                    }
                }
                PendingAction::Remove(key) => {
                    if let Some(op) = self.addrs.remove(&key) {
                        op.deallocate();
                    }
                    if let Some(op) = self.resolves.remove(&key) {
                        op.deallocate();
                    }
                    if let Some(old) = self.entries.remove(&key) {
                        if let Some(fp) = old.info.fingerprint {
                            removed_fps.push(fp);
                        }
                        dirty = true;
                    }
                }
                PendingAction::Resolved {
                    key,
                    iface,
                    hosttarget,
                    port,
                    info,
                } => {
                    if !self.resolves.contains_key(&key) {
                        continue;
                    }
                    if !self.entries.contains_key(&key) && self.entries.len() >= LISTED_MOST {
                        continue;
                    }
                    policy_denied = false;
                    let need_addr = match self.entries.get_mut(&key) {
                        Some(existing) => {
                            let host_changed =
                                existing.hosttarget != hosttarget || existing.iface != iface;
                            existing.info = info;
                            existing.port = port;
                            if host_changed {
                                existing.hosttarget = hosttarget.clone();
                                existing.iface = iface;
                                existing.ips.clear();
                            }
                            host_changed || !self.addrs.contains_key(&key)
                        }
                        None => {
                            self.entries.insert(
                                key.clone(),
                                ResolvedEntry {
                                    info,
                                    hosttarget: hosttarget.clone(),
                                    iface,
                                    port,
                                    addr_gen: 0,
                                    ips: HashSet::new(),
                                },
                            );
                            true
                        }
                    };
                    dirty = true;
                    if need_addr {
                        if let Some(old) = self.addrs.remove(&key) {
                            old.deallocate();
                        }
                        self.next_addr_gen = self.next_addr_gen.wrapping_add(1);
                        let addr_gen = self.next_addr_gen;
                        if let Some(entry) = self.entries.get_mut(&key) {
                            entry.addr_gen = addr_gen;
                        }
                        let Ok(c_host) = CString::new(hosttarget.as_str()) else {
                            continue;
                        };
                        let ctx_ptr = Box::into_raw(Box::new(OpCtx {
                            state: state_ptr,
                            key: key.clone(),
                            addr_gen,
                        }));
                        let mut child = self.main_ref;
                        // SAFETY: Shared child op; `ctx_ptr` is freed by `ChildOp::deallocate`
                        // strictly after `DNSServiceRefDeallocate(child)`.
                        let err = unsafe {
                            DNSServiceGetAddrInfo(
                                &mut child,
                                K_DNS_SERVICE_FLAGS_SHARE_CONNECTION,
                                iface,
                                K_DNS_SERVICE_PROTOCOL_IPV4 | K_DNS_SERVICE_PROTOCOL_IPV6,
                                c_host.as_ptr(),
                                get_addr_info_reply,
                                ctx_ptr.cast(),
                            )
                        };
                        if err == K_DNS_SERVICE_ERR_NO_ERROR && !child.is_null() {
                            self.addrs.insert(
                                key,
                                ChildOp {
                                    sd_ref: child,
                                    ctx: ctx_ptr,
                                },
                            );
                        } else {
                            // SAFETY: Call failed so `child` was not registered.
                            unsafe { drop(Box::from_raw(ctx_ptr)) };
                            if is_dns_sd_policy_denied(err) {
                                policy_denied = true;
                            }
                        }
                    }
                }
                PendingAction::AddrUpdate {
                    key,
                    addr_gen,
                    ip,
                    add,
                } => {
                    if let Some(entry) = self.entries.get_mut(&key)
                        && entry.addr_gen == addr_gen
                    {
                        if add {
                            policy_denied = false;
                            if entry.ips.len() < MAX_ADDRS_PER_GAME * 4 && entry.ips.insert(ip) {
                                dirty = true;
                            }
                        } else if entry.ips.remove(&ip) {
                            dirty = true;
                        }
                    }
                }
            }
        }
        // SAFETY: Exclusive access outside `DNSServiceProcessResult`.
        unsafe { (*state_ptr).policy_denied = policy_denied };
        if (dirty || !removed_fps.is_empty())
            && let Ok(mut guard) = shared.lock()
        {
            guard.entries = self
                .entries
                .iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        (e.info.clone(), e.port, e.ips.iter().copied().collect()),
                    )
                })
                .collect();
            guard.removed_fps.extend(removed_fps);
        }
        policy_denied
    }
}

pub(super) struct MdnsBrowser {
    cmd: mpsc::Sender<BrowserCmd>,
    shared: Arc<Mutex<SharedBrowserData>>,
    policy_denied: Arc<AtomicBool>,
    games: Vec<Found>,
    thread: Option<JoinHandle<()>>,
}

impl MdnsBrowser {
    pub(super) fn new() -> Result<MdnsBrowser, MdnsError> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), MdnsError>>();
        let shared = Arc::new(Mutex::new(SharedBrowserData {
            entries: BTreeMap::new(),
            removed_fps: Vec::new(),
        }));
        let shared_t = shared.clone();
        let policy_denied = Arc::new(AtomicBool::new(false));
        let denied_t = policy_denied.clone();

        let thread = std::thread::Builder::new()
            .name("bonjour-browse".into())
            .spawn(move || {
                let state_ptr = Box::into_raw(Box::new(BrowseState {
                    pending: Vec::new(),
                    policy_denied: false,
                    dirty: false,
                }));
                let mut session = match BrowserSession::open(state_ptr) {
                    Ok(s) => {
                        let _ = ready_tx.send(Ok(()));
                        Some(s)
                    }
                    Err(e) => {
                        if matches!(e, MdnsError::PolicyDenied) {
                            denied_t.store(true, Ordering::Relaxed);
                        }
                        let _ = ready_tx.send(Err(e));
                        // SAFETY: No `BrowserSession` was opened; free `state_ptr`.
                        unsafe { drop(Box::from_raw(state_ptr)) };
                        return;
                    }
                };

                loop {
                    let mut stop = false;
                    let mut refresh = false;
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            BrowserCmd::Stop => {
                                stop = true;
                                break;
                            }
                            BrowserCmd::Refresh => refresh = true,
                        }
                    }
                    if stop {
                        break;
                    }
                    if refresh {
                        // SAFETY: Exclusive access outside `DNSServiceProcessResult`.
                        unsafe {
                            let st = &mut *state_ptr;
                            st.pending.clear();
                            st.policy_denied = false;
                            st.dirty = false;
                        }
                        if let Ok(mut guard) = shared_t.lock() {
                            guard.entries.clear();
                            guard.removed_fps.clear();
                        }
                        if let Some(s) = session.as_mut() {
                            match s.start_browse(state_ptr) {
                                Ok(()) => denied_t.store(false, Ordering::Relaxed),
                                Err(MdnsError::PolicyDenied) => {
                                    denied_t.store(true, Ordering::Relaxed);
                                }
                                Err(MdnsError::Other(_)) => {
                                    if let Some(dead) = session.take() {
                                        dead.close();
                                    }
                                }
                            }
                        }
                        if session.is_none() {
                            match BrowserSession::open(state_ptr) {
                                Ok(s) => {
                                    denied_t.store(false, Ordering::Relaxed);
                                    session = Some(s);
                                }
                                Err(MdnsError::PolicyDenied) => {
                                    denied_t.store(true, Ordering::Relaxed);
                                }
                                Err(MdnsError::Other(_)) => {}
                            }
                        }
                    }

                    if let Some(s) = session.as_mut() {
                        match poll_sd_ref(s.main_ref, 100) {
                            PollOutcome::Idle => {}
                            PollOutcome::Processed => {
                                let denied = s.apply_actions(state_ptr, &shared_t);
                                denied_t.store(denied, Ordering::Relaxed);
                            }
                            PollOutcome::Error(err) => {
                                if is_dns_sd_policy_denied(err) {
                                    denied_t.store(true, Ordering::Relaxed);
                                }
                                if let Some(dead) = session.take() {
                                    dead.close();
                                }
                                if let Ok(mut guard) = shared_t.lock() {
                                    guard.entries.clear();
                                }
                            }
                            PollOutcome::Dead => {
                                if let Some(dead) = session.take() {
                                    dead.close();
                                }
                                if let Ok(mut guard) = shared_t.lock() {
                                    guard.entries.clear();
                                }
                            }
                        }
                    } else {
                        match cmd_rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(BrowserCmd::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                break;
                            }
                            Ok(BrowserCmd::Refresh) => {
                                // SAFETY: Exclusive access while no `BrowserSession` is active.
                                unsafe {
                                    let st = &mut *state_ptr;
                                    st.pending.clear();
                                    st.policy_denied = false;
                                    st.dirty = false;
                                }
                                if let Ok(mut guard) = shared_t.lock() {
                                    guard.entries.clear();
                                    guard.removed_fps.clear();
                                }
                                match BrowserSession::open(state_ptr) {
                                    Ok(s) => {
                                        denied_t.store(false, Ordering::Relaxed);
                                        session = Some(s);
                                    }
                                    Err(MdnsError::PolicyDenied) => {
                                        denied_t.store(true, Ordering::Relaxed);
                                    }
                                    Err(MdnsError::Other(_)) => {}
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                }

                if let Some(s) = session.take() {
                    s.close();
                }
                // SAFETY: Every `DNSServiceRef` referencing `state_ptr` has been deallocated.
                unsafe { drop(Box::from_raw(state_ptr)) };
            })
            .map_err(|e| MdnsError::Other(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(MdnsBrowser {
                cmd: cmd_tx,
                shared,
                policy_denied,
                games: Vec::new(),
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(MdnsError::Other(
                    "Bonjour browser thread exited early".into(),
                ))
            }
        }
    }

    pub(super) fn refresh(&mut self) {
        self.games.clear();
        let _ = self.cmd.send(BrowserCmd::Refresh);
    }

    pub(super) fn poll(&mut self, local_subnets: &[(Ipv4Addr, Ipv4Addr)]) -> Vec<Fingerprint> {
        let Ok(mut guard) = self.shared.lock() else {
            return Vec::new();
        };
        let removed = std::mem::take(&mut guard.removed_fps);
        self.games = guard
            .entries
            .values()
            .filter_map(|(info, port, ips)| {
                let addrs = rank_discovered_addrs(
                    ips.iter().map(|&ip| SocketAddr::new(ip, *port)),
                    local_subnets,
                );
                (!addrs.is_empty()).then(|| Found {
                    info: info.clone(),
                    addrs,
                })
            })
            .collect();
        removed
    }

    pub(super) fn values(&self) -> Vec<Found> {
        self.games.clone()
    }

    pub(super) fn permission_blocked(&self) -> bool {
        self.policy_denied.load(Ordering::Relaxed)
    }
}

impl Drop for MdnsBrowser {
    fn drop(&mut self) {
        let _ = self.cmd.send(BrowserCmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
