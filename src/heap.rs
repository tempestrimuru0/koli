//! Creare, copiare e liberare array di qualsiasi tipo. Il descrittore di un tipo
//! di elemento dice quali stringhe e quali array contiene. Tutto è iterativo, con
//! una pila propria: una struttura profonda un milione di livelli non esaurisce
//! lo stack. Nessuna di queste funzioni può andare in panic.

use crate::runtime::{self, koli_trap, T_LENGTH};
use crate::strings::{try_release, try_retain, Str};

/// Un elemento di array.
pub struct Desc {
    /// Byte dell'elemento: 1 per `bool`, altrimenti 8 per ogni valore.
    pub size: i64,
    /// Posizioni, in byte, delle stringhe.
    pub strs: Vec<u32>,
    /// (posizione, tipo degli elementi) degli array contenuti: ognuno occupa
    /// due parole, puntatore e lunghezza.
    pub arrays: Vec<(u32, u32)>,
}

impl Desc {
    /// Vero se l'elemento non possiede niente: basta copiare i byte.
    fn plain(&self) -> bool {
        self.strs.is_empty() && self.arrays.is_empty()
    }
}

/// I descrittori come parole di 8 byte, per metterli in un eseguibile.
pub fn encode(descs: &[Desc]) -> Vec<u8> {
    let mut words = vec![descs.len() as u64];
    for d in descs {
        words.push(d.size as u64);
        words.push(d.strs.len() as u64);
        words.extend(d.strs.iter().map(|&at| u64::from(at)));
        words.push(d.arrays.len() as u64);
        for &(at, child) in &d.arrays {
            words.push(u64::from(at));
            words.push(u64::from(child));
        }
    }
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// L'inverso di `encode`; la usa il programma base all'avvio.
#[cfg_attr(not(test), allow(dead_code))]
pub fn decode(bytes: &[u8]) -> Option<Vec<Desc>> {
    let mut words = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&w| u64::from_le_bytes(w));
    let count = words.next()?;
    let mut descs = Vec::new();
    for _ in 0..count {
        let size = words.next()? as i64;
        let strs = (0..words.next()?)
            .map(|_| words.next().map(|w| w as u32))
            .collect::<Option<_>>()?;
        let arrays = (0..words.next()?)
            .map(|_| Some((words.next()? as u32, words.next()? as u32)))
            .collect::<Option<_>>()?;
        descs.push(Desc { size, strs, arrays });
    }
    words.next().is_none().then_some(descs)
}

/// Un blocco con `len` elementi di tipo `id`.
type Block = (*mut u8, i64, usize);

/// # Safety
/// `element` ha l'elemento, e `at` è la posizione di un suo campo array.
unsafe fn array_at(element: *const u8, at: u32) -> (*mut u8, i64) {
    let words = element.add(at as usize);
    (
        words.cast::<*mut u8>().read(),
        words.add(8).cast::<i64>().read(),
    )
}

/// I byte di `todo` sono appena stati copiati da valori vivi: ogni stringa guadagna
/// un riferimento e ogni array viene duplicato, a sua volta da sistemare.
///
/// # Safety
/// `table` ha il descrittore di ogni tipo, e il blocco ha gli elementi detti.
#[inline(never)]
unsafe fn own(table: *const Desc, first: Block, pos: i64) {
    // La pila è per i soli array interni: senza, non chiede memoria.
    let mut todo: Vec<Block> = Vec::new();
    let mut next = Some(first);
    while let Some((data, len, id)) = next {
        let d = &*table.add(id);
        if d.plain() {
            next = todo.pop();
            continue;
        }
        for i in 0..len as usize {
            let element = data.add(i * d.size as usize);
            for &at in &d.strs {
                if !try_retain(element.add(at as usize).cast::<Str>().read(), 1) {
                    runtime::corrupted();
                }
            }
            for &(at, child) in &d.arrays {
                let (from, n) = array_at(element, at);
                if from.is_null() {
                    continue;
                }
                let size = (*table.add(child as usize)).size;
                let copy = runtime::koli_new(n, size, pos);
                std::ptr::copy_nonoverlapping(from, copy, (n * size) as usize);
                element.add(at as usize).cast::<*mut u8>().write(copy);
                todo.push((copy, n, child as usize));
            }
        }
        next = todo.pop();
    }
}

/// `array(len, v)`: `len` copie indipendenti di quello che sta in `value`, il cui
/// valore resta al chiamante.
///
/// # Safety
/// `value` ha un elemento di tipo `id`.
pub unsafe extern "C" fn koli_alloc(
    len: i64,
    table: *const Desc,
    id: i64,
    value: *const u8,
    pos: i64,
) -> *mut u8 {
    if len < 0 {
        koli_trap(T_LENGTH, pos);
    }
    let d = &*table.add(id as usize);
    let size = d.size as usize;
    // I numeri e i `bool` si guardano in un colpo.
    let zero = match size {
        8 => value.cast::<u64>().read_unaligned() == 0,
        1 => value.read() == 0,
        _ => std::slice::from_raw_parts(value, size)
            .iter()
            .all(|&b| b == 0),
    };
    let data = runtime::new_block(len, d.size, zero, pos);
    if !zero {
        runtime::fill(data, len, d.size, value);
    }
    if len == 0 {
        return data;
    }
    if d.arrays.is_empty() {
        // Ogni stringa guadagna `len` riferimenti in una volta.
        for &at in &d.strs {
            if !try_retain(value.add(at as usize).cast::<Str>().read(), len) {
                runtime::corrupted();
            }
        }
    } else {
        own(table, (data, len, id as usize), pos);
    }
    data
}

/// Copia in profondità. Non legge l'intestazione di `src`, che la parte di un
/// `par for` non ha.
///
/// # Safety
/// `src` ha `len` elementi vivi di tipo `id`.
pub unsafe extern "C" fn koli_copy(
    src: *const u8,
    len: i64,
    table: *const Desc,
    id: i64,
    pos: i64,
) -> *mut u8 {
    let d = &*table.add(id as usize);
    let data = runtime::new_block(len, d.size, false, pos);
    std::ptr::copy_nonoverlapping(src, data, (len * d.size) as usize);
    if !d.plain() {
        own(table, (data, len, id as usize), pos);
    }
    data
}

/// Libera un array e tutto ciò che possiede. Un puntatore nullo è un valore
/// ceduto: non c'è niente da fare.
///
/// # Safety
/// `data` è nullo, o viene da `koli_new`, `koli_alloc`, `koli_copy` o `koli_push`
/// con elementi di tipo `id`, `len` dei quali vivi.
pub unsafe extern "C" fn koli_free(data: *mut u8, len: i64, table: *const Desc, id: i64) {
    if data.is_null() {
        return;
    }
    let d = &*table.add(id as usize);
    if d.plain() {
        runtime::free_block(data, d.size);
        return;
    }
    free_contents(data, len, table, id as usize);
}

/// `koli_free` di un array i cui elementi possiedono qualcosa. A parte, così il caso
/// più comune non ne paga la pila.
///
/// # Safety
/// Come `koli_free`, con `data` non nullo.
#[inline(never)]
unsafe fn free_contents(data: *mut u8, len: i64, table: *const Desc, id: usize) {
    let mut todo: Vec<Block> = Vec::new();
    let mut next = Some((data, len, id));
    while let Some((data, len, id)) = next {
        let d = &*table.add(id);
        // Prima di leggere gli elementi: in una doppia liberazione sono già sporchi.
        runtime::verify(data);
        for i in 0..len as usize {
            let element = data.add(i * d.size as usize);
            for &at in &d.strs {
                if !try_release(element.add(at as usize).cast::<Str>().read()) {
                    runtime::corrupted();
                }
            }
            for &(at, child) in &d.arrays {
                let (inner, n) = array_at(element, at);
                if inner.is_null() {
                    continue;
                }
                // Un array senza niente dentro, come le righe di una griglia, si
                // libera subito: la pila resta per chi va visitato.
                let c = &*table.add(child as usize);
                if c.plain() {
                    runtime::free_block(inner, c.size);
                } else {
                    todo.push((inner, n, child as usize));
                }
            }
        }
        runtime::free_block(data, d.size);
        next = todo.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_survive_the_executable() {
        let descs = vec![
            Desc {
                size: 1,
                strs: vec![],
                arrays: vec![],
            },
            Desc {
                size: 40,
                strs: vec![0, 32],
                arrays: vec![(8, 0), (24, 1)],
            },
        ];
        let bytes = encode(&descs);
        let back = decode(&bytes).expect("descrittori");
        assert_eq!(encode(&back), bytes);
        assert_eq!(back[1].arrays, [(8, 0), (24, 1)]);
        assert!(decode(&bytes[..bytes.len() - 8]).is_none());
    }
}
