//! Da dove vengono i blocchi di memoria del runtime. I piccoli dalla libreria di
//! sistema. Su Linux i grandi dal nucleo, a pagine da 2 MB: il processore cerca meno
//! traduzioni di indirizzi e il nucleo risponde a una richiesta dove prima erano 512.

#[cfg(any(test, target_os = "linux"))]
use std::alloc::Layout;

#[cfg(target_os = "linux")]
pub use large::{alloc, dealloc, grow};
#[cfg(not(target_os = "linux"))]
pub use small::{alloc, dealloc, grow};

mod small {
    use std::alloc::Layout;
    use std::cell::UnsafeCell;

    /// I blocchi fino a `CLASSES * STEP` byte liberati da un thread restano suoi, in una
    /// lista per misura, e il prossimo della stessa misura li riusa senza `malloc`.
    /// Ogni lista ha al più `KEEP` blocchi: un thread trattiene al più circa mezzo MB.
    const STEP: usize = 16;
    const CLASSES: usize = 32;
    const KEEP: u32 = 64;

    #[derive(Clone, Copy)]
    struct List {
        /// Il primo blocco libero; ognuno comincia con l'indirizzo del successivo.
        first: *mut u8,
        len: u32,
    }

    thread_local! {
        // Senza distruttore: un thread di koli dura quanto il programma.
        static LISTS: UnsafeCell<[List; CLASSES]> = const {
            UnsafeCell::new(
                [List {
                    first: std::ptr::null_mut(),
                    len: 0,
                }; CLASSES],
            )
        };
    }

    /// La classe di un blocco piccolo e la sua misura vera, con cui si chiede e si rende.
    #[inline]
    fn class(layout: Layout) -> Option<(usize, Layout)> {
        let size = layout.size();
        if size > CLASSES * STEP || layout.align() > STEP {
            return None;
        }
        let class = size.saturating_sub(1) / STEP;
        // SAFETY: un multiplo di 16 fino a `CLASSES * STEP`, con allineamento 16.
        let real = unsafe { Layout::from_size_align_unchecked((class + 1) * STEP, STEP) };
        Some((class, real))
    }

    /// Un blocco nuovo, a zero se `zeroed`; nullo se la memoria è finita.
    ///
    /// # Safety
    /// `layout` non è vuoto.
    #[inline]
    pub unsafe fn alloc(layout: Layout, zeroed: bool) -> *mut u8 {
        let Some((class, real)) = class(layout) else {
            return system(layout, zeroed);
        };
        let kept = LISTS.with(|lists| {
            // SAFETY: le liste sono di questo thread, e qui nessun altro le guarda.
            let list = unsafe { &mut (*lists.get())[class] };
            let p = list.first;
            if !p.is_null() {
                // SAFETY: un blocco in lista ha almeno 16 byte, con il successivo all'inizio.
                list.first = unsafe { p.cast::<*mut u8>().read() };
                list.len -= 1;
            }
            p
        });
        if kept.is_null() {
            return system(real, zeroed);
        }
        if zeroed {
            kept.write_bytes(0, layout.size());
        }
        kept
    }

    unsafe fn system(layout: Layout, zeroed: bool) -> *mut u8 {
        if zeroed {
            std::alloc::alloc_zeroed(layout)
        } else {
            std::alloc::alloc(layout)
        }
    }

    /// # Safety
    /// `p` viene da `alloc` con lo stesso `layout`, e non è già stato liberato.
    #[inline]
    pub unsafe fn dealloc(p: *mut u8, layout: Layout) {
        let Some((class, real)) = class(layout) else {
            std::alloc::dealloc(p, layout);
            return;
        };
        let full = LISTS.with(|lists| {
            // SAFETY: come in `alloc`.
            let list = unsafe { &mut (*lists.get())[class] };
            if list.len == KEEP {
                return true;
            }
            // SAFETY: il blocco non è più di nessuno, e ha almeno 16 byte.
            unsafe { p.cast::<*mut u8>().write(list.first) };
            list.first = p;
            list.len += 1;
            false
        });
        if full {
            std::alloc::dealloc(p, real);
        }
    }

    /// Un blocco più grande con gli stessi byte all'inizio; `p` non è più valido.
    /// Nullo se la memoria è finita, e allora `p` resta com'era.
    ///
    /// # Safety
    /// Come `dealloc`; `to` ha lo stesso allineamento e non è più piccolo.
    pub unsafe fn grow(p: *mut u8, from: Layout, to: Layout) -> *mut u8 {
        if class(to).is_some() {
            let new = alloc(to, false);
            if !new.is_null() {
                std::ptr::copy_nonoverlapping(p, new, from.size());
                dealloc(p, from);
            }
            return new;
        }
        // Spesso il blocco si allunga dov'è, o il sistema ne sposta le pagine
        // senza copiare i byte.
        let real = class(from).map_or(from, |(_, real)| real);
        std::alloc::realloc(p, real, to.size())
    }
}

#[cfg(target_os = "linux")]
mod large {
    use std::ffi::{c_int, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::sync::{Mutex, PoisonError};

    use super::{small, Layout};

    extern "C" {
        fn mmap(
            at: *mut c_void,
            len: usize,
            protection: c_int,
            flags: c_int,
            file: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(at: *mut c_void, len: usize) -> c_int;
        fn mremap(at: *mut c_void, len: usize, new: usize, flags: c_int, ...) -> *mut c_void;
        fn madvise(at: *mut c_void, len: usize, advice: c_int) -> c_int;
    }

    const READ_WRITE: c_int = 1 | 2;
    const PRIVATE_ANONYMOUS: c_int = 0x02 | 0x20;
    const MOVE_FIXED: c_int = 1 | 2;
    const HUGE_PAGES: c_int = 14;

    const PAGE: usize = 4096;
    const HUGE: usize = 2 << 20;
    /// Sotto, azzerare pagine grandi usate solo in parte costa più di quanto si guadagni.
    const LARGE: usize = 8 * HUGE;

    /// Due blocchi che cominciano alla stessa distanza da un multiplo di 2 MB si
    /// contendono gli stessi posti nella memoria veloce del processore, e un programma
    /// che li percorre insieme rallenta: ognuno comincia un po' più avanti del
    /// precedente, a rotazione.
    const STEP: usize = (64 << 10) + 512;
    const STARTS: usize = 8;
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// L'ultimo blocco grande liberato, se non è enorme: chi ne crea uno a ogni giro
    /// di un ciclo riusa sempre lo stesso, senza tornare dal nucleo.
    static SPARE: Mutex<Option<(usize, usize)>> = Mutex::new(None);
    const SPARE_LIMIT: usize = 64 << 20;

    fn spare() -> std::sync::MutexGuard<'static, Option<(usize, usize)>> {
        SPARE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// La memoria che un blocco grande occupa, qualunque sia il suo inizio.
    fn span(size: usize) -> usize {
        (size + STEP * STARTS).next_multiple_of(PAGE)
    }

    /// Di quanto un blocco è spostato dall'inizio della sua memoria.
    fn shift(p: usize) -> usize {
        p % HUGE
    }

    /// Memoria nuova, a zero: il blocco comincia `shift` byte dopo un multiplo di 2 MB.
    ///
    /// # Safety
    /// `len` viene da `span`, e `shift` è un multiplo di `STEP` minore di `STEP * STARTS`.
    unsafe fn map(len: usize, shift: usize) -> *mut u8 {
        let Some(room) = len.checked_add(HUGE) else {
            return std::ptr::null_mut();
        };
        let got = mmap(
            std::ptr::null_mut(),
            room,
            READ_WRITE,
            PRIVATE_ANONYMOUS,
            -1,
            0,
        );
        // `MAP_FAILED` è -1.
        if got as isize == -1 {
            return std::ptr::null_mut();
        }
        let start = got.cast::<u8>();
        let before = start.align_offset(HUGE);
        if before > 0 {
            munmap(start.cast(), before);
        }
        let base = start.add(before);
        munmap(base.add(len).cast(), HUGE - before);
        // Solo un consiglio: se il sistema non ne ha, restano le pagine normali.
        madvise(base.cast(), len, HUGE_PAGES);
        base.add(shift)
    }

    /// Come `small::alloc`.
    ///
    /// # Safety
    /// Come `small::alloc`.
    #[inline]
    pub unsafe fn alloc(layout: Layout, zeroed: bool) -> *mut u8 {
        if layout.size() < LARGE {
            return small::alloc(layout, zeroed);
        }
        large(layout, zeroed)
    }

    /// # Safety
    /// Come `small::alloc`; `layout` ha almeno `LARGE` byte.
    #[inline(never)]
    unsafe fn large(layout: Layout, zeroed: bool) -> *mut u8 {
        let len = span(layout.size());
        let kept = spare().take_if(|(_, kept)| *kept == len);
        let Some((p, _)) = kept else {
            return map(len, NEXT.fetch_add(1, Relaxed) % STARTS * STEP);
        };
        let p = p as *mut u8;
        if zeroed {
            p.write_bytes(0, layout.size());
        }
        p
    }

    /// Come `small::dealloc`.
    ///
    /// # Safety
    /// Come `small::dealloc`.
    #[inline]
    pub unsafe fn dealloc(p: *mut u8, layout: Layout) {
        if layout.size() < LARGE {
            return small::dealloc(p, layout);
        }
        unmap(p, layout);
    }

    /// # Safety
    /// Come `small::dealloc`; `layout` ha almeno `LARGE` byte.
    #[inline(never)]
    unsafe fn unmap(p: *mut u8, layout: Layout) {
        let len = span(layout.size());
        let out = if len <= SPARE_LIMIT {
            spare().replace((p as usize, len))
        } else {
            Some((p as usize, len))
        };
        if let Some((p, len)) = out {
            munmap((p - shift(p)) as *mut c_void, len);
        }
    }

    /// Come `small::grow`. I blocchi grandi cambiano indirizzo senza copiare i byte.
    ///
    /// # Safety
    /// Come `small::grow`.
    pub unsafe fn grow(p: *mut u8, from: Layout, to: Layout) -> *mut u8 {
        if to.size() < LARGE {
            return small::grow(p, from, to);
        }
        if from.size() < LARGE {
            let new = alloc(to, false);
            if !new.is_null() {
                std::ptr::copy_nonoverlapping(p, new, from.size());
                small::dealloc(p, from);
            }
            return new;
        }
        // Le pagine si spostano intere, quindi il blocco nuovo comincia come il vecchio.
        let shift = shift(p as usize);
        let new = map(span(to.size()), shift);
        if new.is_null() {
            return new;
        }
        let len = span(from.size());
        let moved = mremap(
            p.sub(shift).cast(),
            len,
            len,
            MOVE_FIXED,
            new.sub(shift).cast::<c_void>(),
        );
        if moved as isize == -1 {
            std::ptr::copy_nonoverlapping(p, new, from.size());
            dealloc(p, from);
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocchi piccoli riusati, anche liberati da un altro thread: a zero quando si
    /// chiede, mai due volte lo stesso fra i vivi, e intatti dopo essere cresciuti.
    #[test]
    fn small_blocks_are_reused_and_stay_apart() {
        let layout = |size| Layout::from_size_align(size, 16).expect("layout");
        for round in 0..3usize {
            // SAFETY: ogni blocco si scrive nei suoi limiti e si libera una volta.
            unsafe {
                let sizes: Vec<usize> = (0..400).map(|i| 1 + (i * 7 + round) % 600).collect();
                let blocks: Vec<*mut u8> = sizes.iter().map(|&n| alloc(layout(n), true)).collect();
                for (i, (&p, &n)) in blocks.iter().zip(&sizes).enumerate() {
                    assert!(!p.is_null() && p.align_offset(16) == 0);
                    assert!(std::slice::from_raw_parts(p, n).iter().all(|&b| b == 0));
                    p.write_bytes(i as u8, n);
                }
                let moved: Vec<(usize, usize, u8)> = blocks
                    .iter()
                    .zip(&sizes)
                    .enumerate()
                    .map(|(i, (&p, &n))| {
                        assert!(std::slice::from_raw_parts(p, n)
                            .iter()
                            .all(|&b| b == i as u8));
                        if i % 3 == 0 {
                            let q = grow(p, layout(n), layout(2 * n));
                            assert!(std::slice::from_raw_parts(q, n)
                                .iter()
                                .all(|&b| b == i as u8));
                            q.write_bytes(i as u8, 2 * n);
                            (q as usize, 2 * n, i as u8)
                        } else {
                            (p as usize, n, i as u8)
                        }
                    })
                    .collect();
                let other = std::thread::spawn(move || {
                    for (p, n, tag) in moved {
                        let p = p as *mut u8;
                        assert!(std::slice::from_raw_parts(p, n).iter().all(|&b| b == tag));
                        dealloc(p, layout(n));
                    }
                });
                other.join().expect("thread");
            }
        }
    }

    #[test]
    fn blocks_of_every_size_keep_their_bytes() {
        let layout = |size| Layout::from_size_align(size, 16).expect("layout");
        for size in [1, 4095, (16 << 20) - 1, 16 << 20, (16 << 20) + 1, 9_000_001] {
            // SAFETY: ogni blocco si scrive nei suoi limiti e si libera una volta.
            unsafe {
                for zeroed in [false, true, true] {
                    let p = alloc(layout(size), zeroed);
                    assert!(!p.is_null() && p.align_offset(16) == 0);
                    let bytes = std::slice::from_raw_parts_mut(p, size);
                    assert!(!zeroed || bytes.iter().all(|&b| b == 0));
                    bytes.fill(7);
                    dealloc(p, layout(size));
                }
                let p = alloc(layout(size), false);
                std::slice::from_raw_parts_mut(p, size).fill(9);
                let p = grow(p, layout(size), layout(2 * size));
                let bytes = std::slice::from_raw_parts_mut(p, 2 * size);
                assert!(bytes[..size].iter().all(|&b| b == 9));
                bytes.fill(3);
                dealloc(p, layout(2 * size));
            }
        }
    }

    /// Più blocchi vivi insieme: nessuno tocca i byte di un altro.
    #[test]
    fn large_blocks_do_not_overlap() {
        let layout = Layout::from_size_align(17 << 20, 16).expect("layout");
        let larger = Layout::from_size_align(34 << 20, 16).expect("layout");
        // SAFETY: come sopra.
        unsafe {
            let mut blocks: Vec<*mut u8> = (0..10).map(|_| alloc(layout, true)).collect();
            for (i, &p) in blocks.iter().enumerate() {
                p.write_bytes(i as u8 + 1, layout.size());
            }
            for p in blocks.iter_mut().step_by(3) {
                *p = grow(*p, layout, larger);
            }
            for (i, &p) in blocks.iter().enumerate() {
                let bytes = std::slice::from_raw_parts(p, layout.size());
                assert!(bytes.iter().all(|&b| b == i as u8 + 1), "{i}");
                dealloc(p, if i % 3 == 0 { larger } else { layout });
            }
        }
    }
}
