//! The built-in city list for the world clock, its search, and the sun's
//! position (day or night at a place).
//!
//! Each city carries its IANA zone, so offsets and daylight saving come from
//! `chrono-tz`; coordinates are for the day/night shading. Any IANA zone not
//! in the list is still found by name (`Europe/Ljubljana`, `Ljubljana`).

use chrono::{DateTime, Datelike, Timelike, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};

/// One city: English name, country, zone, latitude, longitude, and other
/// names people search for (Italian and local spellings).
pub struct City {
    pub name: &'static str,
    pub country: &'static str,
    pub tz: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub aka: &'static [&'static str],
}

macro_rules! cities {
    ($( ($name:expr, $country:expr, $tz:expr, $lat:expr, $lon:expr $(, [$($aka:expr),*])? ) ),* $(,)?) => {
        &[ $( City { name: $name, country: $country, tz: $tz, lat: $lat, lon: $lon, aka: &[$($($aka),*)?] } ),* ]
    };
}

pub static CITIES: &[City] = cities![
    // Europe
    ("Rome", "Italy", "Europe/Rome", 41.9028, 12.4964, ["Roma"]),
    ("Milan", "Italy", "Europe/Rome", 45.4642, 9.19, ["Milano"]),
    ("Naples", "Italy", "Europe/Rome", 40.8518, 14.2681, ["Napoli"]),
    ("Turin", "Italy", "Europe/Rome", 45.0703, 7.6869, ["Torino"]),
    ("Florence", "Italy", "Europe/Rome", 43.7696, 11.2558, ["Firenze"]),
    ("Venice", "Italy", "Europe/Rome", 45.4408, 12.3155, ["Venezia"]),
    ("Bologna", "Italy", "Europe/Rome", 44.4949, 11.3426),
    ("Palermo", "Italy", "Europe/Rome", 38.1157, 13.3615),
    ("Cagliari", "Italy", "Europe/Rome", 39.2238, 9.1217),
    ("Bari", "Italy", "Europe/Rome", 41.1171, 16.8719),
    ("Trieste", "Italy", "Europe/Rome", 45.6495, 13.7768),
    ("London", "United Kingdom", "Europe/London", 51.5074, -0.1278, ["Londra"]),
    ("Edinburgh", "United Kingdom", "Europe/London", 55.9533, -3.1883, ["Edimburgo"]),
    ("Manchester", "United Kingdom", "Europe/London", 53.4808, -2.2426),
    ("Dublin", "Ireland", "Europe/Dublin", 53.3498, -6.2603, ["Dublino"]),
    ("Paris", "France", "Europe/Paris", 48.8566, 2.3522, ["Parigi"]),
    ("Marseille", "France", "Europe/Paris", 43.2965, 5.3698, ["Marsiglia"]),
    ("Lyon", "France", "Europe/Paris", 45.764, 4.8357, ["Lione"]),
    ("Nice", "France", "Europe/Paris", 43.7102, 7.262, ["Nizza"]),
    ("Monaco", "Monaco", "Europe/Monaco", 43.7384, 7.4246, ["Monte Carlo"]),
    ("Berlin", "Germany", "Europe/Berlin", 52.52, 13.405, ["Berlino"]),
    ("Munich", "Germany", "Europe/Berlin", 48.1351, 11.582, ["Monaco di Baviera", "München"]),
    ("Hamburg", "Germany", "Europe/Berlin", 53.5511, 9.9937, ["Amburgo"]),
    ("Frankfurt", "Germany", "Europe/Berlin", 50.1109, 8.6821, ["Francoforte"]),
    ("Cologne", "Germany", "Europe/Berlin", 50.9375, 6.9603, ["Colonia", "Köln"]),
    ("Madrid", "Spain", "Europe/Madrid", 40.4168, -3.7038),
    ("Barcelona", "Spain", "Europe/Madrid", 41.3874, 2.1686, ["Barcellona"]),
    ("Seville", "Spain", "Europe/Madrid", 37.3891, -5.9845, ["Siviglia", "Sevilla"]),
    ("Valencia", "Spain", "Europe/Madrid", 39.4699, -0.3763),
    ("Palma", "Spain", "Europe/Madrid", 39.5696, 2.6502, ["Palma di Maiorca"]),
    ("Las Palmas", "Spain", "Atlantic/Canary", 28.1235, -15.4363, ["Canarie", "Canary Islands"]),
    ("Lisbon", "Portugal", "Europe/Lisbon", 38.7223, -9.1393, ["Lisbona", "Lisboa"]),
    ("Porto", "Portugal", "Europe/Lisbon", 41.1579, -8.6291),
    ("Ponta Delgada", "Portugal", "Atlantic/Azores", 37.7412, -25.6756, ["Azzorre", "Azores"]),
    ("Amsterdam", "Netherlands", "Europe/Amsterdam", 52.3676, 4.9041),
    ("Rotterdam", "Netherlands", "Europe/Amsterdam", 51.9244, 4.4777),
    ("Brussels", "Belgium", "Europe/Brussels", 50.8503, 4.3517, ["Bruxelles"]),
    ("Luxembourg", "Luxembourg", "Europe/Luxembourg", 49.6116, 6.1319, ["Lussemburgo"]),
    ("Zurich", "Switzerland", "Europe/Zurich", 47.3769, 8.5417, ["Zurigo", "Zürich"]),
    ("Geneva", "Switzerland", "Europe/Zurich", 46.2044, 6.1432, ["Ginevra", "Genève"]),
    ("Lugano", "Switzerland", "Europe/Zurich", 46.0037, 8.9511),
    ("Vienna", "Austria", "Europe/Vienna", 48.2082, 16.3738, ["Wien"]),
    ("Prague", "Czechia", "Europe/Prague", 50.0755, 14.4378, ["Praga", "Praha"]),
    ("Warsaw", "Poland", "Europe/Warsaw", 52.2297, 21.0122, ["Varsavia", "Warszawa"]),
    ("Krakow", "Poland", "Europe/Warsaw", 50.0647, 19.945, ["Cracovia", "Kraków"]),
    ("Budapest", "Hungary", "Europe/Budapest", 47.4979, 19.0402),
    ("Bratislava", "Slovakia", "Europe/Bratislava", 48.1486, 17.1077),
    ("Ljubljana", "Slovenia", "Europe/Ljubljana", 46.0569, 14.5058, ["Lubiana"]),
    ("Zagreb", "Croatia", "Europe/Zagreb", 45.815, 15.9819, ["Zagabria"]),
    ("Split", "Croatia", "Europe/Zagreb", 43.5081, 16.4402, ["Spalato"]),
    ("Belgrade", "Serbia", "Europe/Belgrade", 44.7866, 20.4489, ["Belgrado", "Beograd"]),
    ("Sarajevo", "Bosnia and Herzegovina", "Europe/Sarajevo", 43.8563, 18.4131),
    ("Tirana", "Albania", "Europe/Tirane", 41.3275, 19.8187),
    ("Bucharest", "Romania", "Europe/Bucharest", 44.4268, 26.1025, ["Bucarest", "București"]),
    ("Sofia", "Bulgaria", "Europe/Sofia", 42.6977, 23.3219),
    ("Athens", "Greece", "Europe/Athens", 37.9838, 23.7275, ["Atene", "Athína"]),
    ("Thessaloniki", "Greece", "Europe/Athens", 40.6401, 22.9444, ["Salonicco"]),
    ("Valletta", "Malta", "Europe/Malta", 35.8989, 14.5146, ["La Valletta", "Malta"]),
    ("Nicosia", "Cyprus", "Asia/Nicosia", 35.1856, 33.3823, ["Cipro"]),
    ("Istanbul", "Türkiye", "Europe/Istanbul", 41.0082, 28.9784),
    ("Ankara", "Türkiye", "Europe/Istanbul", 39.9334, 32.8597),
    ("Copenhagen", "Denmark", "Europe/Copenhagen", 55.6761, 12.5683, ["Copenaghen", "København"]),
    ("Oslo", "Norway", "Europe/Oslo", 59.9139, 10.7522),
    ("Stockholm", "Sweden", "Europe/Stockholm", 59.3293, 18.0686, ["Stoccolma"]),
    ("Helsinki", "Finland", "Europe/Helsinki", 60.1699, 24.9384),
    ("Reykjavik", "Iceland", "Atlantic/Reykjavik", 64.1466, -21.9426, ["Reykjavík"]),
    ("Tallinn", "Estonia", "Europe/Tallinn", 59.437, 24.7536),
    ("Riga", "Latvia", "Europe/Riga", 56.9496, 24.1052),
    ("Vilnius", "Lithuania", "Europe/Vilnius", 54.6872, 25.2797),
    ("Kyiv", "Ukraine", "Europe/Kyiv", 50.4501, 30.5234, ["Kiev"]),
    ("Minsk", "Belarus", "Europe/Minsk", 53.9006, 27.559),
    ("Chisinau", "Moldova", "Europe/Chisinau", 47.0105, 28.8638),
    ("Moscow", "Russia", "Europe/Moscow", 55.7558, 37.6173, ["Mosca", "Moskva"]),
    ("Saint Petersburg", "Russia", "Europe/Moscow", 59.9311, 30.3609, ["San Pietroburgo"]),
    ("Novosibirsk", "Russia", "Asia/Novosibirsk", 55.0084, 82.9357),
    ("Vladivostok", "Russia", "Asia/Vladivostok", 43.1155, 131.8855),
    // Middle East and Central Asia
    ("Tbilisi", "Georgia", "Asia/Tbilisi", 41.7151, 44.8271),
    ("Yerevan", "Armenia", "Asia/Yerevan", 40.1792, 44.4991, ["Erevan"]),
    ("Baku", "Azerbaijan", "Asia/Baku", 40.4093, 49.8671),
    ("Tel Aviv", "Israel", "Asia/Jerusalem", 32.0853, 34.7818),
    ("Jerusalem", "Israel", "Asia/Jerusalem", 31.7683, 35.2137, ["Gerusalemme"]),
    ("Beirut", "Lebanon", "Asia/Beirut", 33.8938, 35.5018),
    ("Amman", "Jordan", "Asia/Amman", 31.9454, 35.9284),
    ("Damascus", "Syria", "Asia/Damascus", 33.5138, 36.2765, ["Damasco"]),
    ("Baghdad", "Iraq", "Asia/Baghdad", 33.3152, 44.3661),
    ("Tehran", "Iran", "Asia/Tehran", 35.6892, 51.389, ["Teheran"]),
    ("Riyadh", "Saudi Arabia", "Asia/Riyadh", 24.7136, 46.6753, ["Riad"]),
    ("Jeddah", "Saudi Arabia", "Asia/Riyadh", 21.4858, 39.1925, ["Gedda"]),
    ("Kuwait City", "Kuwait", "Asia/Kuwait", 29.3759, 47.9774, ["Kuwait"]),
    ("Doha", "Qatar", "Asia/Qatar", 25.2854, 51.531),
    ("Manama", "Bahrain", "Asia/Bahrain", 26.2285, 50.586),
    ("Dubai", "United Arab Emirates", "Asia/Dubai", 25.2048, 55.2708),
    ("Abu Dhabi", "United Arab Emirates", "Asia/Dubai", 24.4539, 54.3773),
    ("Muscat", "Oman", "Asia/Muscat", 23.588, 58.3829, ["Mascate"]),
    ("Kabul", "Afghanistan", "Asia/Kabul", 34.5553, 69.2075),
    ("Tashkent", "Uzbekistan", "Asia/Tashkent", 41.2995, 69.2401),
    ("Almaty", "Kazakhstan", "Asia/Almaty", 43.222, 76.8512),
    ("Astana", "Kazakhstan", "Asia/Almaty", 51.1605, 71.4704),
    // South Asia
    ("Karachi", "Pakistan", "Asia/Karachi", 24.8607, 67.0011),
    ("Lahore", "Pakistan", "Asia/Karachi", 31.5204, 74.3587),
    ("Islamabad", "Pakistan", "Asia/Karachi", 33.6844, 73.0479),
    ("New Delhi", "India", "Asia/Kolkata", 28.6139, 77.209, ["Delhi", "Nuova Delhi"]),
    ("Mumbai", "India", "Asia/Kolkata", 19.076, 72.8777, ["Bombay"]),
    ("Bengaluru", "India", "Asia/Kolkata", 12.9716, 77.5946, ["Bangalore"]),
    ("Kolkata", "India", "Asia/Kolkata", 22.5726, 88.3639, ["Calcutta"]),
    ("Chennai", "India", "Asia/Kolkata", 13.0827, 80.2707, ["Madras"]),
    ("Kathmandu", "Nepal", "Asia/Kathmandu", 27.7172, 85.324),
    ("Dhaka", "Bangladesh", "Asia/Dhaka", 23.8103, 90.4125),
    ("Colombo", "Sri Lanka", "Asia/Colombo", 6.9271, 79.8612),
    ("Malé", "Maldives", "Indian/Maldives", 4.1755, 73.5093, ["Male", "Maldive", "Maldives"]),
    // East and Southeast Asia
    ("Beijing", "China", "Asia/Shanghai", 39.9042, 116.4074, ["Pechino"]),
    ("Shanghai", "China", "Asia/Shanghai", 31.2304, 121.4737),
    ("Guangzhou", "China", "Asia/Shanghai", 23.1291, 113.2644, ["Canton"]),
    ("Shenzhen", "China", "Asia/Shanghai", 22.5431, 114.0579),
    ("Chengdu", "China", "Asia/Shanghai", 30.5728, 104.0668),
    ("Hong Kong", "China", "Asia/Hong_Kong", 22.3193, 114.1694),
    ("Macau", "China", "Asia/Macau", 22.1987, 113.5439, ["Macao"]),
    ("Taipei", "Taiwan", "Asia/Taipei", 25.033, 121.5654),
    ("Tokyo", "Japan", "Asia/Tokyo", 35.6762, 139.6503, ["Tokio"]),
    ("Osaka", "Japan", "Asia/Tokyo", 34.6937, 135.5023),
    ("Kyoto", "Japan", "Asia/Tokyo", 35.0116, 135.7681),
    ("Sapporo", "Japan", "Asia/Tokyo", 43.0618, 141.3545),
    ("Seoul", "South Korea", "Asia/Seoul", 37.5665, 126.978, ["Seul"]),
    ("Busan", "South Korea", "Asia/Seoul", 35.1796, 129.0756),
    ("Pyongyang", "North Korea", "Asia/Pyongyang", 39.0392, 125.7625),
    ("Ulaanbaatar", "Mongolia", "Asia/Ulaanbaatar", 47.8864, 106.9057, ["Ulan Bator"]),
    ("Bangkok", "Thailand", "Asia/Bangkok", 13.7563, 100.5018),
    ("Phuket", "Thailand", "Asia/Bangkok", 7.8804, 98.3923),
    ("Hanoi", "Vietnam", "Asia/Bangkok", 21.0278, 105.8342),
    ("Ho Chi Minh City", "Vietnam", "Asia/Ho_Chi_Minh", 10.8231, 106.6297, ["Saigon"]),
    ("Phnom Penh", "Cambodia", "Asia/Phnom_Penh", 11.5564, 104.9282),
    ("Yangon", "Myanmar", "Asia/Yangon", 16.8409, 96.1735, ["Rangoon"]),
    ("Kuala Lumpur", "Malaysia", "Asia/Kuala_Lumpur", 3.139, 101.6869),
    ("Singapore", "Singapore", "Asia/Singapore", 1.3521, 103.8198, ["Singapura"]),
    ("Jakarta", "Indonesia", "Asia/Jakarta", -6.2088, 106.8456, ["Giacarta"]),
    ("Denpasar", "Indonesia", "Asia/Makassar", -8.6705, 115.2126, ["Bali"]),
    ("Manila", "Philippines", "Asia/Manila", 14.5995, 120.9842),
    // Oceania
    ("Sydney", "Australia", "Australia/Sydney", -33.8688, 151.2093),
    ("Melbourne", "Australia", "Australia/Melbourne", -37.8136, 144.9631),
    ("Brisbane", "Australia", "Australia/Brisbane", -27.4698, 153.0251),
    ("Perth", "Australia", "Australia/Perth", -31.9505, 115.8605),
    ("Adelaide", "Australia", "Australia/Adelaide", -34.9285, 138.6007),
    ("Darwin", "Australia", "Australia/Darwin", -12.4634, 130.8456),
    ("Hobart", "Australia", "Australia/Hobart", -42.8821, 147.3272),
    ("Auckland", "New Zealand", "Pacific/Auckland", -36.8485, 174.7633),
    ("Wellington", "New Zealand", "Pacific/Auckland", -41.2865, 174.7762),
    ("Suva", "Fiji", "Pacific/Fiji", -18.1248, 178.4501, ["Fiji", "Figi"]),
    ("Nouméa", "New Caledonia", "Pacific/Noumea", -22.2758, 166.458, ["Noumea"]),
    ("Papeete", "French Polynesia", "Pacific/Tahiti", -17.5516, -149.5585, ["Tahiti"]),
    ("Apia", "Samoa", "Pacific/Apia", -13.759, -171.7618),
    ("Honolulu", "United States", "Pacific/Honolulu", 21.3069, -157.8583, ["Hawaii"]),
    // Africa
    ("Cairo", "Egypt", "Africa/Cairo", 30.0444, 31.2357, ["Il Cairo"]),
    ("Alexandria", "Egypt", "Africa/Cairo", 31.2001, 29.9187, ["Alessandria d'Egitto"]),
    ("Tunis", "Tunisia", "Africa/Tunis", 36.8065, 10.1815, ["Tunisi"]),
    ("Algiers", "Algeria", "Africa/Algiers", 36.7538, 3.0588, ["Algeri"]),
    ("Casablanca", "Morocco", "Africa/Casablanca", 33.5731, -7.5898),
    ("Marrakesh", "Morocco", "Africa/Casablanca", 31.6295, -7.9811, ["Marrakech"]),
    ("Tripoli", "Libya", "Africa/Tripoli", 32.8872, 13.1913),
    ("Dakar", "Senegal", "Africa/Dakar", 14.7167, -17.4677),
    ("Accra", "Ghana", "Africa/Accra", 5.6037, -0.187),
    ("Lagos", "Nigeria", "Africa/Lagos", 6.5244, 3.3792),
    ("Abuja", "Nigeria", "Africa/Lagos", 9.0765, 7.3986),
    ("Kinshasa", "DR Congo", "Africa/Kinshasa", -4.4419, 15.2663),
    ("Luanda", "Angola", "Africa/Luanda", -8.839, 13.2894),
    ("Addis Ababa", "Ethiopia", "Africa/Addis_Ababa", 9.032, 38.7469, ["Addis Abeba"]),
    ("Nairobi", "Kenya", "Africa/Nairobi", -1.2921, 36.8219),
    ("Kampala", "Uganda", "Africa/Kampala", 0.3476, 32.5825),
    ("Dar es Salaam", "Tanzania", "Africa/Dar_es_Salaam", -6.7924, 39.2083),
    ("Zanzibar", "Tanzania", "Africa/Dar_es_Salaam", -6.1659, 39.2026),
    ("Kigali", "Rwanda", "Africa/Kigali", -1.9441, 30.0619),
    ("Khartoum", "Sudan", "Africa/Khartoum", 15.5007, 32.5599),
    ("Johannesburg", "South Africa", "Africa/Johannesburg", -26.2041, 28.0473),
    ("Cape Town", "South Africa", "Africa/Johannesburg", -33.9249, 18.4241, ["Città del Capo"]),
    ("Harare", "Zimbabwe", "Africa/Harare", -17.8252, 31.0335),
    ("Maputo", "Mozambique", "Africa/Maputo", -25.9692, 32.5732),
    ("Antananarivo", "Madagascar", "Indian/Antananarivo", -18.8792, 47.5079, ["Madagascar"]),
    ("Port Louis", "Mauritius", "Indian/Mauritius", -20.1609, 57.5012, ["Mauritius"]),
    ("Victoria", "Seychelles", "Indian/Mahe", -4.6191, 55.4513, ["Seychelles"]),
    // North America
    ("New York", "United States", "America/New_York", 40.7128, -74.006, ["NYC"]),
    ("Washington", "United States", "America/New_York", 38.9072, -77.0369, ["Washington DC"]),
    ("Boston", "United States", "America/New_York", 42.3601, -71.0589),
    ("Philadelphia", "United States", "America/New_York", 39.9526, -75.1652, ["Filadelfia"]),
    ("Miami", "United States", "America/New_York", 25.7617, -80.1918),
    ("Atlanta", "United States", "America/New_York", 33.749, -84.388),
    ("Detroit", "United States", "America/Detroit", 42.3314, -83.0458),
    ("Chicago", "United States", "America/Chicago", 41.8781, -87.6298),
    ("Houston", "United States", "America/Chicago", 29.7604, -95.3698),
    ("Dallas", "United States", "America/Chicago", 32.7767, -96.797),
    ("New Orleans", "United States", "America/Chicago", 29.9511, -90.0715),
    ("Denver", "United States", "America/Denver", 39.7392, -104.9903),
    ("Phoenix", "United States", "America/Phoenix", 33.4484, -112.074),
    ("Salt Lake City", "United States", "America/Denver", 40.7608, -111.891),
    ("Los Angeles", "United States", "America/Los_Angeles", 34.0522, -118.2437, ["LA"]),
    ("San Francisco", "United States", "America/Los_Angeles", 37.7749, -122.4194),
    ("Las Vegas", "United States", "America/Los_Angeles", 36.1699, -115.1398),
    ("Seattle", "United States", "America/Los_Angeles", 47.6062, -122.3321),
    ("San Diego", "United States", "America/Los_Angeles", 32.7157, -117.1611),
    ("Anchorage", "United States", "America/Anchorage", 61.2181, -149.9003, ["Alaska"]),
    ("Toronto", "Canada", "America/Toronto", 43.6532, -79.3832),
    ("Montreal", "Canada", "America/Toronto", 45.5017, -73.5673, ["Montréal"]),
    ("Ottawa", "Canada", "America/Toronto", 45.4215, -75.6972),
    ("Vancouver", "Canada", "America/Vancouver", 49.2827, -123.1207),
    ("Calgary", "Canada", "America/Edmonton", 51.0447, -114.0719),
    ("Winnipeg", "Canada", "America/Winnipeg", 49.8951, -97.1384),
    ("Halifax", "Canada", "America/Halifax", 44.6488, -63.5752),
    ("St. John's", "Canada", "America/St_Johns", 47.5615, -52.7126, ["Saint John's", "Terranova"]),
    ("Mexico City", "Mexico", "America/Mexico_City", 19.4326, -99.1332, ["Città del Messico", "Ciudad de México"]),
    ("Guadalajara", "Mexico", "America/Mexico_City", 20.6597, -103.3496),
    ("Cancún", "Mexico", "America/Cancun", 21.1619, -86.8515, ["Cancun"]),
    ("Tijuana", "Mexico", "America/Tijuana", 32.5149, -117.0382),
    // Central America and the Caribbean
    ("Guatemala City", "Guatemala", "America/Guatemala", 14.6349, -90.5069, ["Città del Guatemala"]),
    ("San José", "Costa Rica", "America/Costa_Rica", 9.9281, -84.0907, ["Costa Rica"]),
    ("Panama City", "Panama", "America/Panama", 8.9824, -79.5199, ["Panama"]),
    ("Havana", "Cuba", "America/Havana", 23.1136, -82.3666, ["L'Avana", "La Habana", "Avana"]),
    ("Santo Domingo", "Dominican Republic", "America/Santo_Domingo", 18.4861, -69.9312),
    ("San Juan", "Puerto Rico", "America/Puerto_Rico", 18.4655, -66.1057),
    ("Kingston", "Jamaica", "America/Jamaica", 17.9712, -76.7936, ["Giamaica"]),
    // South America
    ("Bogotá", "Colombia", "America/Bogota", 4.711, -74.0721, ["Bogota"]),
    ("Medellín", "Colombia", "America/Bogota", 6.2442, -75.5812, ["Medellin"]),
    ("Caracas", "Venezuela", "America/Caracas", 10.4806, -66.9036),
    ("Quito", "Ecuador", "America/Guayaquil", -0.1807, -78.4678),
    ("Lima", "Peru", "America/Lima", -12.0464, -77.0428),
    ("La Paz", "Bolivia", "America/La_Paz", -16.4897, -68.1193),
    ("Santiago", "Chile", "America/Santiago", -33.4489, -70.6693, ["Santiago del Cile"]),
    ("Buenos Aires", "Argentina", "America/Argentina/Buenos_Aires", -34.6037, -58.3816),
    ("Montevideo", "Uruguay", "America/Montevideo", -34.9011, -56.1645),
    ("Asunción", "Paraguay", "America/Asuncion", -25.2637, -57.5759, ["Asuncion"]),
    ("São Paulo", "Brazil", "America/Sao_Paulo", -23.5505, -46.6333, ["Sao Paulo", "San Paolo"]),
    ("Rio de Janeiro", "Brazil", "America/Sao_Paulo", -22.9068, -43.1729, ["Rio"]),
    ("Brasília", "Brazil", "America/Sao_Paulo", -15.7975, -47.8919, ["Brasilia"]),
    ("Manaus", "Brazil", "America/Manaus", -3.119, -60.0217),
    ("Recife", "Brazil", "America/Recife", -8.0476, -34.877),
    // Atlantic and polar
    ("Nuuk", "Greenland", "America/Nuuk", 64.1814, -51.6941, ["Groenlandia", "Greenland"]),
    ("Praia", "Cape Verde", "Atlantic/Cape_Verde", 14.933, -23.5133, ["Capo Verde"]),
    ("Hamilton", "Bermuda", "Atlantic/Bermuda", 32.2949, -64.7814, ["Bermuda"]),
    ("UTC", "Coordinated Universal Time", "UTC", f64::NAN, f64::NAN, ["GMT", "Zulu"]),
];

/// Lowercase and strip the accents people leave out when typing.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ș' | 'ş' => 's',
            'ț' | 'ţ' => 't',
            '_' | '-' => ' ',
            c => c,
        })
        .collect()
}

/// A search hit, ready for the window or a tool: the city (or a bare zone).
#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub country: String,
    pub tz: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

impl Place {
    fn from_city(c: &City) -> Self {
        Self {
            name: c.name.into(),
            country: c.country.into(),
            tz: c.tz.into(),
            lat: (!c.lat.is_nan()).then_some(c.lat),
            lon: (!c.lon.is_nan()).then_some(c.lon),
        }
    }

    fn from_zone(tz: &str) -> Self {
        let name = tz.rsplit('/').next().unwrap_or(tz).replace('_', " ");
        let region = tz.split('/').next().unwrap_or("").replace('_', " ");
        Self { name, country: if region == tz { String::new() } else { region }, tz: tz.into(), lat: None, lon: None }
    }

    pub fn zone(&self) -> Option<Tz> {
        self.tz.parse().ok()
    }
}

/// Cities (and then bare IANA zones) matching `query`, best first.
pub fn search(query: &str, limit: usize) -> Vec<Place> {
    let q = fold(query.trim());
    if q.is_empty() {
        return Vec::new();
    }
    // Rank: 0 exact name/alias, 1 prefix, 2 word prefix, 3 contains, 4 country.
    let rank = |hay: &str| -> Option<u8> {
        let h = fold(hay);
        if h == q {
            Some(0)
        } else if h.starts_with(&q) {
            Some(1)
        } else if h.split(' ').any(|w| w.starts_with(&q)) {
            Some(2)
        } else if q.len() >= 3 && h.contains(&q) {
            Some(3)
        } else {
            None
        }
    };
    let mut hits: Vec<(u8, usize, Place)> = Vec::new();
    for (i, c) in CITIES.iter().enumerate() {
        let best = std::iter::once(c.name)
            .chain(c.aka.iter().copied())
            .chain(std::iter::once(c.tz))
            .filter_map(rank)
            .min()
            .or_else(|| rank(c.country).map(|r| r.max(2) + 2));
        if let Some(r) = best {
            hits.push((r, i, Place::from_city(c)));
        }
    }
    hits.sort_by_key(|(r, i, _)| (*r, *i));
    let mut out: Vec<Place> = hits.into_iter().map(|(_, _, p)| p).collect();
    if out.len() < limit {
        // Zones not covered by the list: "Ljubljana" is, "Europe/Busingen" is not.
        for tz in chrono_tz::TZ_VARIANTS.iter() {
            let name = tz.name();
            if out.iter().any(|p| p.tz == name) || name.starts_with("Etc/") || !name.contains('/') {
                continue;
            }
            let last = name.rsplit('/').next().unwrap_or(name);
            if rank(last).is_some_and(|r| r <= 2) || fold(name) == q {
                out.push(Place::from_zone(name));
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    out.truncate(limit);
    out
}

/// The best single match for a tool's `city` parameter.
pub fn resolve(query: &str) -> Option<Place> {
    if let Ok(tz) = query.trim().parse::<Tz>() {
        let name = tz.name();
        return Some(CITIES.iter().find(|c| c.tz == name && fold(c.name) == fold(name.rsplit('/').next().unwrap_or(""))).map(Place::from_city).unwrap_or_else(|| Place::from_zone(name)));
    }
    search(query, 1).into_iter().next()
}

/// The sun's elevation in degrees at `lat`/`lon` at `when` (NOAA's simplified
/// solar position; good to a fraction of a degree, plenty for day/night).
pub fn sun_elevation(lat: f64, lon: f64, when: DateTime<Utc>) -> f64 {
    let day = when.ordinal() as f64;
    let hour = when.hour() as f64 + when.minute() as f64 / 60.0 + when.second() as f64 / 3600.0;
    let gamma = 2.0 * std::f64::consts::PI / 365.0 * (day - 1.0 + (hour - 12.0) / 24.0);
    let eqtime = 229.18
        * (0.000075 + 0.001868 * gamma.cos() - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());
    let decl = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();
    let true_solar_minutes = hour * 60.0 + eqtime + 4.0 * lon;
    let hour_angle = (true_solar_minutes / 4.0 - 180.0).to_radians();
    let lat_r = lat.to_radians();
    let cos_zenith = lat_r.sin() * decl.sin() + lat_r.cos() * decl.cos() * hour_angle.cos();
    90.0 - cos_zenith.clamp(-1.0, 1.0).acos().to_degrees()
}

/// The next sunrise or sunset at a place after `when`, looked for over a day, to the
/// minute: `true` is a sunrise. `None` where the sun does neither (polar day and night).
pub fn next_sun(lat: f64, lon: f64, when: DateTime<Utc>) -> Option<(bool, DateTime<Utc>)> {
    let up = |min: i64| sun_elevation(lat, lon, when + chrono::Duration::minutes(min)) > -0.833;
    let now = up(0);
    let hit = (1..=24 * 6).map(|n| n * 10).find(|&m| up(m) != now)?;
    let min = (hit - 9..=hit).find(|&m| up(m) != now)?;
    Some((!now, when + chrono::Duration::minutes(min)))
}

/// The city that stands for a time zone where the user has none of their own there: the
/// first one of the list with it.
pub fn of_zone(tz: &str) -> Option<Place> {
    let city = tz.rsplit('/').next()?.replace('_', " ");
    let found = search(&city, 8);
    found.iter().find(|p| p.tz == tz && p.lat.is_some()).cloned()
}

/// Day or night at a place: by the sun when its coordinates are known,
/// otherwise by the local hour (07:00 to 19:00 is day).
pub fn is_day(lat: Option<f64>, lon: Option<f64>, when: DateTime<Utc>, local_hour: u32) -> bool {
    match (lat, lon) {
        (Some(lat), Some(lon)) => sun_elevation(lat, lon, when) > -0.833,
        _ => (7..19).contains(&local_hour),
    }
}

/// The JSON shape the window and the tools share for a place at `now`.
pub fn place_json(p: &Place, now: DateTime<Utc>) -> Value {
    let Some(tz) = p.zone() else {
        return json!({ "name": p.name, "country": p.country, "tz": p.tz, "error": "unknown time zone" });
    };
    let local = now.with_timezone(&tz);
    use chrono::Offset;
    let offset = local.offset().fix().local_minus_utc();
    json!({
        "name": p.name,
        "country": p.country,
        "tz": p.tz,
        "lat": p.lat,
        "lon": p.lon,
        "offset_seconds": offset,
        "offset": crate::time::offset_label(offset),
        "local_time": local.format("%H:%M").to_string(),
        "local_date": local.format("%Y-%m-%d").to_string(),
        "weekday": local.format("%A").to_string(),
        "is_day": is_day(p.lat, p.lon, now, local.hour()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn the_next_sunset_and_sunrise() {
        let rome = of_zone("Europe/Rome").unwrap();
        assert_eq!(rome.name, "Rome");
        let (lat, lon) = (rome.lat.unwrap(), rome.lon.unwrap());
        let noon = Utc.with_ymd_and_hms(2026, 12, 23, 11, 0, 0).unwrap();
        let (rises, at) = next_sun(lat, lon, noon).unwrap();
        assert!(!rises);
        // 16:42 there, give or take the model's few minutes.
        let off = at - Utc.with_ymd_and_hms(2026, 12, 23, 15, 42, 0).unwrap();
        assert!(off.num_minutes().abs() <= 4, "{at}");
        assert!(next_sun(lat, lon, at).unwrap().0);
        // The sun does not rise in Tromso in December.
        assert_eq!(next_sun(69.65, 18.96, noon), None);
    }

    #[test]
    fn every_zone_in_the_list_is_known() {
        for c in CITIES {
            assert!(c.tz.parse::<Tz>().is_ok(), "{} has unknown zone {}", c.name, c.tz);
            if !c.lat.is_nan() {
                assert!((-90.0..=90.0).contains(&c.lat) && (-180.0..=180.0).contains(&c.lon), "{}", c.name);
            }
        }
    }

    #[test]
    fn search_ranks_and_aliases() {
        assert_eq!(search("Rome", 5)[0].name, "Rome");
        assert_eq!(search("roma", 5)[0].name, "Rome");
        assert_eq!(search("londra", 5)[0].tz, "Europe/London");
        assert_eq!(search("sao paulo", 5)[0].name, "São Paulo");
        assert!(search("new", 10).iter().any(|p| p.name == "New York"));
        assert_eq!(search("japan", 5)[0].country, "Japan");
        // A zone that is not in the list.
        let hits = search("Busingen", 5);
        assert_eq!(hits[0].tz, "Europe/Busingen");
        assert!(search("", 5).is_empty());
    }

    #[test]
    fn resolve_zone_names() {
        assert_eq!(resolve("Asia/Tokyo").unwrap().name, "Tokyo");
        assert_eq!(resolve("America/Argentina/Buenos_Aires").unwrap().name, "Buenos Aires");
        assert_eq!(resolve("Pacific/Chatham").unwrap().name, "Chatham");
        assert_eq!(resolve("Tokio").unwrap().name, "Tokyo");
        assert_eq!(resolve("UTC").unwrap().tz, "UTC");
    }

    #[test]
    fn day_and_night() {
        // Noon UTC in June: London is in daylight, Sydney is dark.
        let when = Utc.with_ymd_and_hms(2026, 6, 21, 12, 0, 0).unwrap();
        assert!(sun_elevation(51.5, -0.13, when) > 50.0);
        assert!(sun_elevation(-33.87, 151.21, when) < 0.0);
        // Polar night in Tromsø in December, even at local noon.
        let noon = Utc.with_ymd_and_hms(2026, 12, 21, 11, 0, 0).unwrap();
        assert!(!is_day(Some(69.65), Some(18.96), noon, 12));
        // No coordinates: by the hour.
        assert!(is_day(None, None, noon, 12));
        assert!(!is_day(None, None, noon, 23));
    }

    #[test]
    fn place_json_reports_offset() {
        let when = Utc.with_ymd_and_hms(2026, 12, 5, 12, 0, 0).unwrap();
        let v = place_json(&resolve("Kathmandu").unwrap(), when);
        assert_eq!(v["offset"], "+05:45");
        assert_eq!(v["local_time"], "17:45");
    }
}
