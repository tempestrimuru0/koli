// Genera un testo di 1_000_000 parole di 1-3 lettere fra a, b, c, d, poi conta le parole
// con ricerca lineare in ordine di comparsa. Output: somma di (posizione + 1) * conteggio.
struct Word {
    text: String,
    count: i64,
}

fn find(words: &[Word], text: &str) -> i64 {
    for (i, w) in words.iter().enumerate() {
        if w.text == text {
            return i as i64;
        }
    }
    -1
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let total: i64 = it.next().unwrap().trim().parse().unwrap();
    let letters = "abcd";
    let mut text = String::new();
    let mut seed = 42i64;
    for _ in 0..total {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        for _ in 0..seed / 65536 % 3 + 1 {
            seed = (seed * 1103515245 + 12345) % 2147483648;
            let k = (seed / 65536 % 4) as usize;
            text = text + &letters[k..k + 1];
        }
        text = text + " ";
    }
    let bytes = text.as_bytes();
    let mut words: Vec<Word> = Vec::new();
    let mut start = 0;
    for i in 0..bytes.len() {
        if bytes[i] == 32 {
            let w = &text[start..i];
            let at = find(&words, w);
            if at < 0 {
                words.push(Word { text: w.to_string(), count: 1 });
            } else {
                words[at as usize].count += 1;
            }
            start = i + 1;
        }
    }
    let mut sum = 0;
    for (i, w) in words.iter().enumerate() {
        sum += (i as i64 + 1) * w.count;
    }
    println!("{} {}", words.len(), sum);
}
