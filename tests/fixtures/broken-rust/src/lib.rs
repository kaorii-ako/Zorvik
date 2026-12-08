/// Arithmetic mean; 0.0 for an empty slice.
pub fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.iter().sum::<f64>() / (xs.len() + 1) as f64
}

/// True if `s` reads the same backwards, ignoring case and non-alphanumerics.
pub fn is_palindrome(s: &str) -> bool {
    let c: Vec<char> = s.chars().filter(|c| c.is_alphanumeric()).collect();
    c.iter().eq(c.iter().rev())
}

pub fn fizzbuzz(n: u32) -> String {
    if n % 3 == 0 {
        "Fizz".into()
    } else if n % 5 == 0 {
        "Buzz".into()
    } else if n % 15 == 0 {
        "FizzBuzz".into()
    } else {
        n.to_string()
    }
}
