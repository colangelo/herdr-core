//! The Objective-C runtime through dlopen, as `macos_appkit` uses it: no
//! framework is linked, so SSH starts and tests never load AppKit.

use std::ffi::{CStr, c_char, c_void};
use std::io;

pub(super) type Id = *mut c_void;
pub(super) type Sel = *mut c_void;

/// `objc_getClass`, `sel_registerName` and `objc_msgSend`, after loading the
/// frameworks whose classes the caller sends to.
pub(super) struct Runtime {
    class: unsafe extern "C" fn(*const c_char) -> Id,
    selector: unsafe extern "C" fn(*const c_char) -> Sel,
    send: *mut c_void,
}

impl Runtime {
    pub(super) fn load(frameworks: &[&CStr]) -> io::Result<Self> {
        for framework in frameworks {
            // SAFETY: dlopen takes a NUL-terminated path; a null handle is checked.
            let handle = unsafe { libc::dlopen(framework.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL) };
            if handle.is_null() {
                return Err(io::Error::other(format!("cannot load {}", framework.to_string_lossy())));
            }
        }
        let symbol = |name: &CStr| {
            // SAFETY: dlsym with RTLD_DEFAULT looks a NUL-terminated name up.
            let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
            if found.is_null() {
                Err(io::Error::other(format!("{} unavailable", name.to_string_lossy())))
            } else {
                Ok(found)
            }
        };
        let class = symbol(c"objc_getClass")?;
        let selector = symbol(c"sel_registerName")?;
        let send = symbol(c"objc_msgSend")?;
        // SAFETY: these are the runtime's own functions, with these C signatures.
        unsafe {
            Ok(Self {
                class: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const c_char) -> Id>(class),
                selector: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const c_char) -> Sel>(selector),
                send,
            })
        }
    }

    /// A class by name; null when no loaded framework defines it.
    pub(super) fn class(&self, name: &CStr) -> Id {
        // SAFETY: objc_getClass reads a NUL-terminated name and returns nil when unknown.
        unsafe { (self.class)(name.as_ptr()) }
    }

    pub(super) fn sel(&self, name: &CStr) -> Sel {
        // SAFETY: sel_registerName interns a NUL-terminated name.
        unsafe { (self.selector)(name.as_ptr()) }
    }

    /// `objc_msgSend` as the function type `F` of one message's signature.
    ///
    /// # Safety
    /// `F` must be an `extern "C"` function pointer type whose arguments and
    /// return match the selector the result is called with.
    pub(super) unsafe fn send<F: Copy>(&self) -> F {
        debug_assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<*mut c_void>());
        // SAFETY: the caller names the message's real signature.
        unsafe { std::mem::transmute_copy::<*mut c_void, F>(&self.send) }
    }

    /// `[[cls alloc] init]`, or null.
    pub(super) fn new_object(&self, class: &CStr) -> Id {
        let class = self.class(class);
        if class.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: alloc and init take no arguments and return an object.
        unsafe {
            let object: unsafe extern "C" fn(Id, Sel) -> Id = self.send();
            object(object(class, self.sel(c"alloc")), self.sel(c"init"))
        }
    }

    /// An `NSString` holding `text`, or null.
    pub(super) fn string(&self, text: &str) -> Id {
        let class = self.class(c"NSString");
        if class.is_null() {
            return std::ptr::null_mut();
        }
        const UTF8: usize = 4;
        // SAFETY: initWithBytes:length:encoding: copies `len` bytes it is given.
        unsafe {
            let alloc: unsafe extern "C" fn(Id, Sel) -> Id = self.send();
            let init: unsafe extern "C" fn(Id, Sel, *const u8, usize, usize) -> Id = self.send();
            init(
                alloc(class, self.sel(c"alloc")),
                self.sel(c"initWithBytes:length:encoding:"),
                text.as_ptr(),
                text.len(),
                UTF8,
            )
        }
    }

    /// The text of an `NSString`, or of an `NSError`'s `localizedDescription`.
    pub(super) fn text(&self, object: Id) -> String {
        if object.is_null() {
            return String::new();
        }
        // SAFETY: respondsToSelector:, localizedDescription and UTF8String are
        // sent only to objects that answer them; UTF8String is NUL-terminated.
        unsafe {
            let responds: unsafe extern "C" fn(Id, Sel, Sel) -> i8 = self.send();
            let object_of: unsafe extern "C" fn(Id, Sel) -> Id = self.send();
            let utf8: unsafe extern "C" fn(Id, Sel) -> *const c_char = self.send();
            let described = self.sel(c"localizedDescription");
            let string = if responds(object, self.sel(c"respondsToSelector:"), described) != 0 {
                object_of(object, described)
            } else {
                object
            };
            if string.is_null() || responds(string, self.sel(c"respondsToSelector:"), self.sel(c"UTF8String")) == 0 {
                return String::new();
            }
            let bytes = utf8(string, self.sel(c"UTF8String"));
            if bytes.is_null() { String::new() } else { CStr::from_ptr(bytes).to_string_lossy().into_owned() }
        }
    }
}

/// The layout of a global Objective-C block (the Block ABI), for an API
/// that takes a completion handler. A global block is never copied or freed.
#[repr(C)]
pub(super) struct GlobalBlock<F> {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: F,
    descriptor: *const BlockDescriptor,
}

#[repr(C)]
pub(super) struct BlockDescriptor {
    reserved: usize,
    size: usize,
}

const BLOCK_IS_GLOBAL: i32 = 1 << 28;

impl<F> GlobalBlock<F> {
    /// A block that runs `invoke`, leaked: it lives as long as the process,
    /// which is how long the API may hold it.
    pub(super) fn leak(invoke: F) -> io::Result<*mut Self> {
        // SAFETY: dlsym looks the runtime's global block class up.
        let isa = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_NSConcreteGlobalBlock".as_ptr()) };
        if isa.is_null() {
            return Err(io::Error::other("_NSConcreteGlobalBlock unavailable"));
        }
        let descriptor = Box::leak(Box::new(BlockDescriptor { reserved: 0, size: std::mem::size_of::<Self>() }));
        Ok(Box::leak(Box::new(Self { isa, flags: BLOCK_IS_GLOBAL, reserved: 0, invoke, descriptor })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_global_block_has_the_block_abi_layout() {
        type Invoke = unsafe extern "C" fn(*mut c_void);
        let word = std::mem::size_of::<usize>();
        assert_eq!(std::mem::offset_of!(GlobalBlock<Invoke>, flags), word);
        assert_eq!(std::mem::offset_of!(GlobalBlock<Invoke>, invoke), word + 8);
        assert_eq!(std::mem::offset_of!(GlobalBlock<Invoke>, descriptor), word * 2 + 8);
        assert_eq!(std::mem::size_of::<BlockDescriptor>(), word * 2);
    }

    #[test]
    fn strings_round_trip_through_foundation() {
        let runtime = Runtime::load(&[c"/System/Library/Frameworks/Foundation.framework/Foundation"]).unwrap();
        let text = "Herdr Max Core 0.1.22 is running · 51 terminals";
        assert_eq!(runtime.text(runtime.string(text)), text);
    }

    #[test]
    fn a_leaked_global_block_is_flagged_global() {
        unsafe extern "C" fn invoke(_block: *mut c_void) {}
        let block = GlobalBlock::leak(invoke as unsafe extern "C" fn(*mut c_void)).unwrap();
        // SAFETY: leak returned a live, initialised block.
        let block = unsafe { &*block };
        assert_eq!(block.flags, BLOCK_IS_GLOBAL);
        assert!(!block.isa.is_null());
    }
}
