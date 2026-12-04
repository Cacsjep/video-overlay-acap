//! Camera libraries are opened at run time (dlopen), never linked: the binary starts on any device
//! and reports what is missing instead of failing to load.

/// Opens a library by name. The error names the library.
pub fn open(name: &str) -> Result<libloading::Library, String> {
    unsafe { libloading::Library::new(name) }.map_err(|e| format!("{name}: {e}"))
}

/// Looks up a function as a plain function pointer that stays valid while the library is held.
///
/// # Safety
/// `T` must be the `unsafe extern "C" fn` type of the C declaration.
pub unsafe fn symbol<T: Copy>(library: &libloading::Library, name: &str) -> Result<T, String> {
    library.get::<T>(name.as_bytes()).map(|s| *s).map_err(|e| format!("{name}: {e}"))
}

/// Declares a struct of C functions and an `open(file)` that looks every one of them up.
/// The field names are the C names.
#[macro_export]
macro_rules! library {
    ($(#[$meta:meta])* $name:ident { $( fn $f:ident($($a:ty),* $(,)?) $(-> $r:ty)?; )* }) => {
        $(#[$meta])*
        #[allow(non_snake_case)]
        pub struct $name {
            $( pub $f: unsafe extern "C" fn($($a),*) $(-> $r)?, )*
            #[allow(dead_code)]
            pub library: libloading::Library,
        }
        impl $name {
            pub fn open(file: &str) -> Result<Self, String> {
                unsafe {
                    let library = $crate::dl::open(file)?;
                    Ok(Self { $( $f: $crate::dl::symbol(&library, stringify!($f))?, )* library })
                }
            }
        }
    };
}
