//! Spotting a place name typed as a search keyword ("apple tokyo japan"),
//! so lugh can suggest `-l "Tokyo, Japan"` instead of silently matching it as text.

const COUNTRIES: &[&str] = &[
    "Argentina",
    "Australia",
    "Austria",
    "Bangladesh",
    "Belgium",
    "Brazil",
    "Canada",
    "Chile",
    "China",
    "Colombia",
    "Czechia",
    "Denmark",
    "Egypt",
    "Estonia",
    "Finland",
    "France",
    "Germany",
    "Greece",
    "Hong Kong",
    "Hungary",
    "India",
    "Indonesia",
    "Ireland",
    "Israel",
    "Italy",
    "Japan",
    "Kenya",
    "Malaysia",
    "Mexico",
    "Netherlands",
    "New Zealand",
    "Nigeria",
    "Norway",
    "Pakistan",
    "Peru",
    "Philippines",
    "Poland",
    "Portugal",
    "Qatar",
    "Romania",
    "Saudi Arabia",
    "Singapore",
    "South Africa",
    "South Korea",
    "Korea",
    "Spain",
    "Sweden",
    "Switzerland",
    "Taiwan",
    "Thailand",
    "Turkey",
    "Ukraine",
    "United Arab Emirates",
    "UAE",
    "United Kingdom",
    "UK",
    "United States",
    "USA",
    "Vietnam",
];

const CITIES: &[&str] = &[
    "Amsterdam",
    "Austin",
    "Bandung",
    "Bangalore",
    "Bengaluru",
    "Bangkok",
    "Barcelona",
    "Beijing",
    "Berlin",
    "Boston",
    "Brisbane",
    "Buenos Aires",
    "Cairo",
    "Chicago",
    "Copenhagen",
    "Dallas",
    "Delhi",
    "Dubai",
    "Dublin",
    "Fukuoka",
    "Hanoi",
    "Helsinki",
    "Ho Chi Minh City",
    "Hyderabad",
    "Istanbul",
    "Jakarta",
    "Kuala Lumpur",
    "Kyoto",
    "Lagos",
    "Lisbon",
    "London",
    "Los Angeles",
    "Madrid",
    "Manila",
    "Melbourne",
    "Mexico City",
    "Milan",
    "Mumbai",
    "Munich",
    "Nagoya",
    "Nairobi",
    "New York",
    "Osaka",
    "Oslo",
    "Paris",
    "Prague",
    "Pune",
    "San Francisco",
    "Sao Paulo",
    "Seattle",
    "Seoul",
    "Shanghai",
    "Shenzhen",
    "Stockholm",
    "Surabaya",
    "Sydney",
    "Taipei",
    "Tel Aviv",
    "Tokyo",
    "Toronto",
    "Vancouver",
    "Vienna",
    "Warsaw",
    "Yokohama",
    "Zurich",
];

fn lower_words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// The longest entry of `list` that `words` ends with.
fn tail_match(words: &[String], list: &[&'static str]) -> Option<(&'static str, usize)> {
    list.iter()
        .filter_map(|name| {
            let n = lower_words(name);
            (n.len() <= words.len() && words[words.len() - n.len()..] == n[..])
                .then_some((*name, n.len()))
        })
        .max_by_key(|(_, len)| *len)
}

/// If the keywords end with a place, returns the suggested `--location` and the
/// keywords without it. At least one non-place keyword must remain.
pub fn split_trailing_place(keywords: &str) -> Option<(String, String)> {
    let words = lower_words(keywords);
    let originals: Vec<&str> = keywords.split_whitespace().collect();
    if originals.len() != words.len() {
        return None;
    }
    let mut rest = words.len();
    let mut location = String::new();
    if let Some((country, n)) = tail_match(&words, COUNTRIES) {
        rest -= n;
        location = country.to_string();
        if let Some((city, n)) = tail_match(&words[..rest], CITIES) {
            rest -= n;
            location = format!("{city}, {country}");
        }
    } else if let Some((city, n)) = tail_match(&words, CITIES) {
        rest -= n;
        location = city.to_string();
    }
    (!location.is_empty() && rest > 0).then(|| (location, originals[..rest].join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(k: &str) -> Option<(String, String)> {
        split_trailing_place(k)
    }

    #[test]
    fn finds_city_and_country() {
        assert_eq!(
            s("apple tokyo japan"),
            Some(("Tokyo, Japan".into(), "apple".into()))
        );
        assert_eq!(
            s("Rust engineer Jakarta"),
            Some(("Jakarta".into(), "Rust engineer".into()))
        );
        assert_eq!(
            s("backend new york"),
            Some(("New York".into(), "backend".into()))
        );
        assert_eq!(
            s("data united kingdom"),
            Some(("United Kingdom".into(), "data".into()))
        );
    }

    #[test]
    fn leaves_plain_keywords_alone() {
        assert_eq!(s("rust engineer"), None);
        assert_eq!(s("japan"), None); // nothing left to search for
        assert_eq!(s("japanese translator"), None);
    }
}
