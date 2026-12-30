//! Offline label points, not server geolocation. Natural Earth 1:10m Admin 0
//! Countries 5.1.1, public domain (https://www.naturalearthdata.com/about/terms-of-use/).
//! https://naturalearth.s3.amazonaws.com/10m_cultural/ne_10m_admin_0_countries.zip
//! SHA-256 ce1ac7036499a0edd641fbc093cd209a98f96a49d2eca8480aaacad35138a7f6
//! From the UTF-8 DBF, use two-letter ISO_A2_EH and ISO_A2 values. For repeated
//! codes prefer a matching ISO_A2 and then the most populous feature. LABEL_X/Y
//! are preserved at f32 precision. NAME_ZHT, NAME_ZH and NAME_EN use short
//! display forms for some regions, e.g. Taiwan, China and South Korea.
use crate::language::Language;

// Code, Traditional Chinese, Simplified Chinese, English, longitude, latitude.
type Region = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    f32,
    f32,
);

// Preserve the source label coordinates when regenerating this static table.
#[allow(clippy::excessive_precision)]
#[rustfmt::skip]
static REGIONS: &[Region] = &[
    ("AD", "安道爾", "安道尔", "Andorra", 1.539409, 42.54764),
    ("AE", "阿聯酋", "阿联酋", "United Arab Emirates", 54.547256, 23.466285),
    ("AF", "阿富汗", "阿富汗", "Afghanistan", 66.49659, 34.16426),
    ("AG", "安地卡及巴布達", "安提瓜和巴布达", "Antigua and Barbuda", -61.79061, 17.35225),
    ("AI", "安圭拉", "安圭拉", "Anguilla", -63.02636, 18.24298),
    ("AL", "阿爾巴尼亞", "阿尔巴尼亚", "Albania", 20.11384, 40.654855),
    ("AM", "亞美尼亞", "亚美尼亚", "Armenia", 44.800564, 40.459077),
    ("AO", "安哥拉", "安哥拉", "Angola", 17.98425, -12.182762),
    ("AQ", "南極洲", "南极洲", "Antarctica", 35.885455, -79.84322),
    ("AR", "阿根廷", "阿根廷", "Argentina", -64.17333, -33.50116),
    ("AS", "美屬薩摩亞", "美属萨摩亚", "American Samoa", -170.74715, -14.32671),
    ("AT", "奧地利", "奥地利", "Austria", 14.130515, 47.51886),
    ("AU", "澳洲", "澳大利亚", "Australia", 134.04972, -24.129522),
    ("AW", "阿魯巴", "阿鲁巴", "Aruba", -69.972795, 12.5174),
    ("AX", "奧蘭", "奥兰", "Åland", 19.86967, 60.156467),
    ("AZ", "亞塞拜然", "阿塞拜疆", "Azerbaijan", 47.210994, 40.402387),
    ("BA", "波士尼亞與赫塞哥維納", "波斯尼亚和黑塞哥维那", "Bosnia and Herzegovina", 18.06841, 44.09105),
    ("BB", "巴貝多", "巴巴多斯", "Barbados", -59.568966, 13.163709),
    ("BD", "孟加拉", "孟加拉国", "Bangladesh", 89.68496, 24.214956),
    ("BE", "比利時", "比利时", "Belgium", 4.800448, 50.785392),
    ("BF", "布基納法索", "布基纳法索", "Burkina Faso", -1.36388, 12.673048),
    ("BG", "保加利亞", "保加利亚", "Bulgaria", 25.15709, 42.508785),
    ("BH", "巴林", "巴林", "Bahrain", 50.554816, 26.055972),
    ("BI", "蒲隆地", "布隆迪", "Burundi", 29.917086, -3.332836),
    ("BJ", "貝南", "贝宁", "Benin", 2.352018, 10.324775),
    ("BL", "聖巴瑟米", "圣巴泰勒米", "Saint Barthélemy", -62.833193, 17.901987),
    ("BM", "百慕達", "百慕大", "Bermuda", -64.76357, 32.296592),
    ("BN", "汶萊", "文莱", "Brunei", 114.55194, 4.448298),
    ("BO", "玻利維亞", "玻利维亚", "Bolivia", -64.59343, -16.666015),
    ("BR", "巴西", "巴西", "Brazil", -49.55945, -12.098687),
    ("BS", "巴哈馬", "巴哈马", "The Bahamas", -77.14669, 26.401789),
    ("BT", "不丹", "不丹", "Bhutan", 90.04029, 27.536685),
    ("BW", "波札那", "博茨瓦纳", "Botswana", 24.179216, -22.102634),
    ("BY", "白俄羅斯", "白俄罗斯", "Belarus", 28.417701, 53.821888),
    ("BZ", "貝里斯", "伯利兹", "Belize", -88.71296, 17.202068),
    ("CA", "加拿大", "加拿大", "Canada", -101.9107, 60.324287),
    ("CD", "剛果民主共和國", "刚果民主共和国", "Democratic Republic of the Congo", 23.45883, -1.858167),
    ("CF", "中非共和國", "中非共和国", "Central African Republic", 20.906897, 6.989681),
    ("CG", "剛果共和國", "刚果共和国", "Republic of the Congo", 15.9005, 0.142331),
    ("CH", "瑞士", "瑞士", "Switzerland", 7.463965, 46.719114),
    ("CI", "象牙海岸", "科特迪瓦", "Ivory Coast", -5.568618, 7.49139),
    ("CK", "庫克群島", "库克群岛", "Cook Islands", -159.78567, -21.215993),
    ("CL", "智利", "智利", "Chile", -72.31887, -38.15177),
    ("CM", "喀麥隆", "喀麦隆", "Cameroon", 12.473488, 4.585041),
    ("CN", "中國", "中国", "China", 106.33729, 32.498178),
    ("CO", "哥倫比亞", "哥伦比亚", "Colombia", -73.17435, 3.373111),
    ("CR", "哥斯大黎加", "哥斯达黎加", "Costa Rica", -84.07792, 10.0651),
    ("CU", "古巴", "古巴", "Cuba", -77.97585, 21.334024),
    ("CV", "維德角", "佛得角", "Cape Verde", -23.639434, 15.074761),
    ("CW", "古拉索", "库拉索", "Curaçao", -68.92058, 12.145039),
    ("CY", "賽普勒斯", "塞浦路斯", "Cyprus", 33.084182, 34.91333),
    ("CZ", "捷克共和國", "捷克", "Czech Republic", 15.377555, 49.882364),
    ("DE", "德國", "德国", "Germany", 9.678348, 50.961733),
    ("DJ", "吉布地", "吉布提", "Djibouti", 42.498825, 11.976343),
    ("DK", "丹麥", "丹麦", "Denmark", 9.018163, 55.966965),
    ("DM", "多米尼克", "多米尼克", "Dominica", -61.34496, 15.458829),
    ("DO", "多明尼加", "多米尼加", "Dominican Republic", -70.654, 19.104137),
    ("DZ", "阿爾及利亞", "阿尔及利亚", "Algeria", 2.808241, 27.397406),
    ("EC", "厄瓜多爾", "厄瓜多尔", "Ecuador", -78.188375, -1.259076),
    ("EE", "愛沙尼亞", "爱沙尼亚", "Estonia", 25.867126, 58.724865),
    ("EG", "埃及", "埃及", "Egypt", 29.445837, 26.186173),
    ("EH", "西撒哈拉", "西撒哈拉", "Western Sahara", -12.630304, 23.967592),
    ("ER", "厄利垂亞", "厄立特里亚", "Eritrea", 38.285566, 15.787401),
    ("ES", "西班牙", "西班牙", "Spain", -3.464718, 40.090953),
    ("ET", "衣索比亞", "埃塞俄比亚", "Ethiopia", 39.0886, 8.032795),
    ("FI", "芬蘭", "芬兰", "Finland", 27.27645, 63.25236),
    ("FJ", "斐濟", "斐济", "Fiji", 177.97543, -17.8261),
    ("FK", "福克蘭群島", "福克兰群岛", "Falkland Islands", -58.7386, -51.608913),
    ("FM", "密克羅尼西亞聯邦", "密克罗尼西亚联邦", "Federated States of Micronesia", 158.23402, 6.887553),
    ("FO", "法羅群島", "法罗群岛", "Faroe Islands", -7.058429, 62.185604),
    ("FR", "法國", "法国", "France", 2.552275, 46.696113),
    ("GA", "加彭", "加蓬", "Gabon", 11.835939, -0.437739),
    ("GB", "英國", "英国", "United Kingdom", -2.116346, 54.40274),
    ("GD", "格瑞那達", "格林纳达", "Grenada", -61.68046, 12.113156),
    ("GE", "喬治亞", "格鲁吉亚", "Georgia", 43.735724, 41.870087),
    ("GG", "根西", "根西", "Guernsey", -2.561736, 49.46353),
    ("GH", "迦納", "加纳", "Ghana", -1.036941, 7.717639),
    ("GI", "直布羅陀", "直布罗陀", "Gibraltar", -5.3467, 36.129426),
    ("GL", "格陵蘭", "格陵兰", "Greenland", -39.33525, 74.31939),
    ("GM", "甘比亞", "冈比亚", "The Gambia", -14.998318, 13.641721),
    ("GN", "幾內亞", "几内亚", "Guinea", -10.016402, 10.618516),
    ("GQ", "赤道幾內亞", "赤道几内亚", "Equatorial Guinea", 8.9902, 2.333),
    ("GR", "希臘", "希腊", "Greece", 21.72568, 39.492763),
    ("GS", "南喬治亞與南桑威奇", "南乔治亚和南桑威奇群岛", "South Georgia and the South Sandwich Islands", -31.063179, -55.683402),
    ("GT", "瓜地馬拉", "危地马拉", "Guatemala", -90.49713, 14.982133),
    ("GU", "關島", "关岛", "Guam", 144.70361, 13.354173),
    ("GW", "幾內亞比索", "几内亚比绍", "Guinea-Bissau", -14.52413, 12.163712),
    ("GY", "圭亞那", "圭亚那", "Guyana", -58.942643, 5.124317),
    ("HK", "香港", "香港", "Hong Kong", 114.09777, 22.44883),
    ("HM", "赫德島和麥克唐納群島", "赫德岛和麦克唐纳群岛", "Heard Island and McDonald Islands", 73.50521, -53.103462),
    ("HN", "宏都拉斯", "洪都拉斯", "Honduras", -86.8876, 14.794801),
    ("HR", "克羅地亞", "克罗地亚", "Croatia", 16.37241, 45.805799),
    ("HT", "海地", "海地", "Haiti", -72.22405, 19.263784),
    ("HU", "匈牙利", "匈牙利", "Hungary", 19.447867, 47.08684),
    ("ID", "印尼", "印度尼西亚", "Indonesia", 101.89295, -0.954404),
    ("IE", "愛爾蘭", "爱尔兰", "Ireland", -7.798588, 53.078726),
    ("IL", "以色列", "以色列", "Israel", 34.847915, 30.911148),
    ("IM", "曼島", "马恩岛", "Isle of Man", -4.530069, 54.220833),
    ("IN", "印度", "印度", "India", 79.358105, 22.686852),
    ("IO", "英屬印度洋領地", "英属印度洋领地", "British Indian Ocean Territory", 71.34835, -6.190826),
    ("IQ", "伊拉克", "伊拉克", "Iraq", 43.26181, 33.09403),
    ("IR", "伊朗", "伊朗", "Iran", 54.931495, 32.166225),
    ("IS", "冰島", "冰岛", "Iceland", -18.673711, 64.77929),
    ("IT", "意大利", "意大利", "Italy", 11.076907, 44.732482),
    ("JE", "澤西", "泽西", "Jersey", -2.090146, 49.220808),
    ("JM", "牙買加", "牙买加", "Jamaica", -77.318767, 18.137124),
    ("JO", "約旦", "约旦", "Jordan", 36.37599, 30.805025),
    ("JP", "日本", "日本", "Japan", 138.44217, 36.142538),
    ("KE", "肯亞", "肯尼亚", "Kenya", 37.90763, 0.549043),
    ("KG", "吉爾吉斯", "吉尔吉斯斯坦", "Kyrgyzstan", 74.53264, 41.66854),
    ("KH", "柬埔寨", "柬埔寨", "Cambodia", 104.50487, 12.647584),
    ("KI", "吉里巴斯", "基里巴斯", "Kiribati", -157.38458, 1.820437),
    ("KM", "葛摩", "科摩罗", "Comoros", 43.318094, -11.727683),
    ("KN", "聖克里斯多福與尼維斯", "圣基茨和尼维斯", "Saint Kitts and Nevis", -62.757975, 17.336558),
    ("KP", "北韓", "朝鲜", "North Korea", 126.44452, 39.885252),
    ("KR", "韓國", "韩国", "South Korea", 128.1295, 36.384924),
    ("KW", "科威特", "科威特", "Kuwait", 47.314, 29.413628),
    ("KY", "開曼群島", "开曼群岛", "Cayman Islands", -81.24055, 19.319862),
    ("KZ", "哈薩克", "哈萨克斯坦", "Kazakhstan", 68.68555, 49.05415),
    ("LA", "寮國", "老挝", "Laos", 102.53391, 19.431821),
    ("LB", "黎巴嫩", "黎巴嫩", "Lebanon", 35.992892, 34.13337),
    ("LC", "聖露西亞", "圣卢西亚", "Saint Lucia", -60.980094, 13.892371),
    ("LI", "列支敦斯登", "列支敦士登", "Liechtenstein", 9.559439, 47.111405),
    ("LK", "斯里蘭卡", "斯里兰卡", "Sri Lanka", 80.704823, 7.581097),
    ("LR", "賴比瑞亞", "利比里亚", "Liberia", -9.460379, 6.447177),
    ("LS", "賴索托", "莱索托", "Lesotho", 28.24664, -29.480158),
    ("LT", "立陶宛", "立陶宛", "Lithuania", 24.089932, 55.103703),
    ("LU", "盧森堡", "卢森堡", "Luxembourg", 6.07762, 49.73373),
    ("LV", "拉脫維亞", "拉脱维亚", "Latvia", 25.458723, 57.06687),
    ("LY", "利比亞", "利比亚", "Libya", 18.011015, 26.638944),
    ("MA", "摩洛哥", "摩洛哥", "Morocco", -7.187296, 31.650723),
    ("MC", "摩納哥", "摩纳哥", "Monaco", 7.398291, 43.73965),
    ("MD", "摩爾多瓦", "摩尔多瓦", "Moldova", 28.487904, 47.434999),
    ("ME", "蒙特內哥羅", "黑山", "Montenegro", 19.143727, 42.8031),
    ("MF", "法屬聖馬丁", "法属圣马丁", "Saint Martin", -63.0494, 18.081302),
    ("MG", "馬達加斯加", "马达加斯加", "Madagascar", 46.704241, -18.628288),
    ("MH", "馬紹爾群島", "马绍尔群岛", "Marshall Islands", 171.1936, 7.082568),
    ("MK", "北馬其頓", "北马其顿", "North Macedonia", 21.55584, 41.558223),
    ("ML", "馬利共和國", "马里", "Mali", -2.038455, 18.692713),
    ("MM", "緬甸", "缅甸", "Myanmar", 95.8045, 21.573855),
    ("MN", "蒙古國", "蒙古国", "Mongolia", 104.150405, 45.997488),
    ("MO", "澳門", "澳门", "Macau", 113.55604, 22.129735),
    ("MP", "北馬里亞納群島", "北马里亚纳群岛", "Northern Mariana Islands", 145.734397, 15.188188),
    ("MR", "茅利塔尼亞", "毛里塔尼亚", "Mauritania", -9.740299, 19.587062),
    ("MS", "蒙哲臘", "蒙特塞拉特", "Montserrat", -62.18825, 16.73717),
    ("MT", "馬耳他", "马耳他", "Malta", 14.433005, 35.892886),
    ("MU", "模里西斯", "毛里求斯", "Mauritius", 57.56585, -20.299506),
    ("MV", "馬爾地夫", "马尔代夫", "Maldives", 73.50755, 4.174441),
    ("MW", "馬拉威", "马拉维", "Malawi", 33.60808, -13.386737),
    ("MX", "墨西哥", "墨西哥", "Mexico", -102.28945, 23.919988),
    ("MY", "馬來西亞", "马来西亚", "Malaysia", 113.83708, 2.528667),
    ("MZ", "莫三比克", "莫桑比克", "Mozambique", 37.83789, -13.94323),
    ("NA", "納米比亞", "纳米比亚", "Namibia", 17.108166, -20.575298),
    ("NC", "新喀里多尼亞", "新喀里多尼亚", "New Caledonia", 165.084, -21.064697),
    ("NE", "尼日", "尼日尔", "Niger", 9.504356, 17.446195),
    ("NF", "諾福克島", "诺福克岛", "Norfolk Island", 167.95453, -29.033042),
    ("NG", "奈及利亞", "尼日利亚", "Nigeria", 7.50322, 9.439799),
    ("NI", "尼加拉瓜", "尼加拉瓜", "Nicaragua", -85.069347, 12.670697),
    ("NL", "荷蘭", "荷兰", "Netherlands", 5.61144, 52.42221),
    ("NO", "挪威", "挪威", "Norway", 9.679975, 61.357092),
    ("NP", "尼泊爾", "尼泊尔", "Nepal", 83.639914, 28.297925),
    ("NR", "諾魯", "瑙鲁", "Nauru", 166.932644, -0.520261),
    ("NU", "紐埃", "纽埃", "Niue", -169.86256, -19.045956),
    ("NZ", "新西蘭", "新西兰", "New Zealand", 172.787, -39.759),
    ("OM", "阿曼", "阿曼", "Oman", 57.33655, 22.120427),
    ("PA", "巴拿馬", "巴拿马", "Panama", -80.352106, 8.72198),
    ("PE", "秘魯", "秘鲁", "Peru", -72.90016, -12.976679),
    ("PF", "法屬玻里尼西亞", "法属波利尼西亚", "French Polynesia", -149.46157, -17.62808),
    ("PG", "巴布亞紐幾內亞", "巴布亚新几内亚", "Papua New Guinea", 143.91022, -5.695285),
    ("PH", "菲律賓", "菲律宾", "Philippines", 122.465, 11.198),
    ("PK", "巴基斯坦", "巴基斯坦", "Pakistan", 68.54563, 29.328389),
    ("PL", "波蘭", "波兰", "Poland", 19.490468, 51.990316),
    ("PM", "聖皮埃與密克隆群島", "圣皮埃尔和密克隆", "Saint Pierre and Miquelon", -56.33235, 47.040344),
    ("PN", "皮特肯群島", "皮特凯恩群岛", "Pitcairn Islands", -128.31754, -24.364576),
    ("PR", "波多黎各", "波多黎各", "Puerto Rico", -66.481065, 18.234668),
    ("PS", "巴勒斯坦", "巴勒斯坦", "Palestine", 35.29134, 32.047431),
    ("PT", "葡萄牙", "葡萄牙", "Portugal", -8.271754, 39.606675),
    ("PW", "帛琉", "帕劳", "Palau", 134.58016, 7.518252),
    ("PY", "巴拉圭", "巴拉圭", "Paraguay", -60.146394, -21.67451),
    ("QA", "卡達", "卡塔尔", "Qatar", 51.14351, 25.237383),
    ("RO", "羅馬尼亞", "罗马尼亚", "Romania", 24.972624, 45.73324),
    ("RS", "塞爾維亞", "塞尔维亚", "Serbia", 20.787989, 44.18992),
    ("RU", "俄羅斯", "俄罗斯", "Russia", 44.68647, 58.249357),
    ("RW", "盧旺達", "卢旺达", "Rwanda", 30.103894, -1.897196),
    ("SA", "沙烏地阿拉伯", "沙特阿拉伯", "Saudi Arabia", 44.6996, 23.806908),
    ("SB", "索羅門群島", "所罗门群岛", "Solomon Islands", 159.17047, -8.029548),
    ("SC", "塞席爾", "塞舌尔", "Seychelles", 55.480175, -4.676659),
    ("SD", "蘇丹", "苏丹", "Sudan", 29.260657, 16.330746),
    ("SE", "瑞典", "瑞典", "Sweden", 19.01705, 65.85918),
    ("SG", "新加坡", "新加坡", "Singapore", 103.816925, 1.366587),
    ("SH", "聖赫勒拿", "圣赫勒拿", "Saint Helena", -5.71262, -15.950487),
    ("SI", "斯洛維尼亞", "斯洛文尼亚", "Slovenia", 14.915312, 46.06076),
    ("SK", "斯洛伐克", "斯洛伐克", "Slovakia", 19.049868, 48.734044),
    ("SL", "獅子山", "塞拉利昂", "Sierra Leone", -11.763677, 8.617449),
    ("SM", "聖馬力諾", "圣马力诺", "San Marino", 12.441206, 43.933916),
    ("SN", "塞內加爾", "塞内加尔", "Senegal", -14.778586, 15.138125),
    ("SO", "索馬利亞", "索马里", "Somalia", 45.19238, 3.568925),
    ("SR", "蘇利南", "苏里南", "Suriname", -55.91094, 4.143987),
    ("SS", "南蘇丹", "南苏丹", "South Sudan", 30.39015, 7.230477),
    ("ST", "聖多美普林西比", "圣多美和普林西比", "São Tomé and Príncipe", 7.021, 0.9709),
    ("SV", "薩爾瓦多", "萨尔瓦多", "El Salvador", -88.89012, 13.685371),
    ("SX", "荷屬聖馬丁", "荷属圣马丁", "Sint Maarten", -63.070133, 18.04088),
    ("SY", "敘利亞", "叙利亚", "Syria", 38.277783, 35.006636),
    ("SZ", "史瓦帝尼", "斯威士兰", "Eswatini", 31.467264, -26.533676),
    ("TC", "土克凱可群島", "特克斯和凯科斯群岛", "Turks and Caicos Islands", -71.7527, 21.81663),
    ("TD", "查德", "乍得", "Chad", 18.64504, 15.142959),
    ("TF", "法屬南部和南極領地", "法属南部和南极领地", "French Southern and Antarctic Lands", 69.12214, -49.303721),
    ("TG", "多哥", "多哥", "Togo", 1.058113, 8.80722),
    ("TH", "泰國", "泰国", "Thailand", 101.0732, 15.45974),
    ("TJ", "塔吉克", "塔吉克斯坦", "Tajikistan", 72.587276, 38.199835),
    ("TL", "東帝汶", "东帝汶", "East Timor", 125.854679, -8.803705),
    ("TM", "土庫曼", "土库曼斯坦", "Turkmenistan", 58.676647, 39.855246),
    ("TN", "突尼西亞", "突尼斯", "Tunisia", 9.007881, 33.687263),
    ("TO", "東加", "汤加", "Tonga", -175.16301, -21.210026),
    ("TR", "土耳其", "土耳其", "Turkey", 34.508268, 39.345388),
    ("TT", "千里達及托巴哥", "特立尼达和多巴哥", "Trinidad and Tobago", -60.9184, 10.9989),
    ("TV", "吐瓦魯", "图瓦卢", "Tuvalu", 179.209587, -8.513717),
    ("TW", "台灣", "台湾", "Taiwan", 120.8682, 23.652408),
    ("TZ", "坦尚尼亞", "坦桑尼亚", "Tanzania", 34.959183, -6.051866),
    ("UA", "烏克蘭", "乌克兰", "Ukraine", 32.140865, 49.72474),
    ("UG", "烏干達", "乌干达", "Uganda", 32.948555, 1.972589),
    ("UM", "美國本土外小島嶼", "美国本土外小岛屿", "United States Minor Outlying Islands", 166.64453, 19.285663),
    ("US", "美國", "美国", "United States", -97.482602, 39.53848),
    ("UY", "烏拉圭", "乌拉圭", "Uruguay", -55.96694, -32.96113),
    ("UZ", "烏茲別克", "乌兹别克斯坦", "Uzbekistan", 64.00543, 41.693603),
    ("VA", "梵蒂岡", "梵蒂冈", "Vatican City", 12.453418, 41.903323),
    ("VC", "聖文森及格瑞那丁", "圣文森特和格林纳丁斯", "Saint Vincent and the Grenadines", -61.3359, 13.0879),
    ("VE", "委內瑞拉", "委内瑞拉", "Venezuela", -64.59938, 7.182476),
    ("VG", "英屬維京群島", "英属维尔京群岛", "British Virgin Islands", -64.63661, 18.426606),
    ("VI", "美屬維京群島", "美属维尔京群岛", "United States Virgin Islands", -64.779172, 17.746706),
    ("VN", "越南", "越南", "Vietnam", 105.38729, 21.715416),
    ("VU", "萬那杜", "瓦努阿图", "Vanuatu", 166.908762, -15.37153),
    ("WF", "瓦利斯和富圖納", "瓦利斯和富图纳", "Wallis and Futuna", -178.13744, -14.286415),
    ("WS", "薩摩亞", "萨摩亚", "Samoa", -172.438241, -13.639139),
    ("XK", "科索沃", "科索沃", "Kosovo", 20.86072, 42.593587),
    ("YE", "葉門", "也门", "Yemen", 45.874383, 15.328226),
    ("ZA", "南非", "南非", "South Africa", 23.665734, -29.708776),
    ("ZM", "尚比亞", "赞比亚", "Zambia", 26.395298, -14.660804),
    ("ZW", "辛巴威", "津巴布韦", "Zimbabwe", 29.925444, -18.91164),
];

fn region(code: &str) -> Option<&'static Region> {
    let i = REGIONS.binary_search_by(|r| r.0.cmp(code)).ok()?;
    Some(&REGIONS[i])
}

pub(super) fn place(code: &str, lang: Language) -> Option<(&'static str, f32, f32)> {
    let mut key = <[u8; 2]>::try_from(code.as_bytes()).ok()?;
    key.make_ascii_uppercase();
    let r = region(std::str::from_utf8(&key).ok()?)?;
    Some((lang.pick(r.1, r.2, r.3), r.4, r.5))
}

fn country_name(word: &str) -> Option<&'static str> {
    match word {
        "臺灣" | "臺湾" => Some("TW"),
        "南韓" | "南韩" => Some("KR"),
        "澳大利亞" => Some("AU"),
        "印度尼西亞" => Some("ID"),
        "義大利" => Some("IT"),
        "紐西蘭" => Some("NZ"),
        _ => REGIONS
            .iter()
            .find(|r| r.1 == word || r.2 == word)
            .map(|r| r.0),
    }
}

fn indicator(ch: char) -> bool {
    ('🇦'..='🇿').contains(&ch)
}

// A repeated country is fine (e.g. 🇭🇰 HK). Never pick a side of a multi-hop name.
fn merge(selected: &mut Option<&'static str>, code: &'static str) -> Option<()> {
    if selected.is_some_and(|other| other != code) {
        return None;
    }
    *selected = Some(code);
    Some(())
}

/// Only explicit node-label hints. No URL parsing, DNS, TLD or substring guessing.
pub(super) fn hint(name: &str) -> Option<String> {
    if name.contains(['.', ':', '@', '\\', '%', '。', '．']) {
        return None;
    }
    let mut selected = None;
    let mut chars = name.chars();
    while let Some(ch) = chars.next() {
        if indicator(ch) {
            let next = chars.next().filter(|c| indicator(*c))?;
            let letter = |c: char| b'A' + (c as u32 - '🇦' as u32) as u8;
            let key = [letter(ch), letter(next)];
            merge(&mut selected, region(std::str::from_utf8(&key).ok()?)?.0)?;
        }
    }

    let mut explicit = selected.is_some();
    let tokens = name.split(|c: char| {
        c.is_whitespace() || indicator(c) || "-_–—/|[]()【】（）·,，→".contains(c)
    });
    let mut number_before = false;
    for token in tokens.filter(|t| !t.is_empty()) {
        let number = token.bytes().all(|b| b.is_ascii_digit());
        if number_before && matches!(token, "GB" | "MS") {
            return None;
        }
        number_before = number;
        if token.len() == 2
            && token.bytes().all(|b| b.is_ascii_uppercase())
            && let Some(r) = region(token)
        {
            merge(&mut selected, r.0)?;
            // Common words and protocol names need a number, a flag or a full name.
            explicit |= !matches!(
                token,
                "AI" | "AM"
                    | "AS"
                    | "AT"
                    | "BE"
                    | "BY"
                    | "DO"
                    | "ID"
                    | "IN"
                    | "IS"
                    | "IT"
                    | "ME"
                    | "MY"
                    | "NO"
                    | "SO"
                    | "SS"
                    | "TO"
                    | "TV"
            );
        } else if token.starts_with(|c: char| ('一'..='鿿').contains(&c))
            && let Some(code) = country_name(token)
        {
            merge(&mut selected, code)?;
            explicit = true;
        } else if selected.is_some() && number {
            explicit = true;
        }
    }
    selected.filter(|_| explicit).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_points_are_sorted_unique_localized_and_in_bounds() {
        assert_eq!(REGIONS.len(), 239);
        assert!(REGIONS.windows(2).all(|w| w[0].0 < w[1].0));
        for &(code, hant, hans, en, x, y) in REGIONS {
            assert!(code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase()));
            assert!((-180.0..=180.0).contains(&x) && (-90.0..=90.0).contains(&y));
            assert!(!hant.is_empty() && !hans.is_empty() && !en.is_empty());
            assert_eq!(place(code, Language::En), Some((en, x, y)));
            assert_eq!(place(code, Language::Hant), Some((hant, x, y)));
            assert_eq!(place(code, Language::Hans), Some((hans, x, y)));
        }
        assert_eq!(place("tw", Language::Hant).unwrap().0, "台灣");
        assert_eq!(place("SG", Language::Hans).unwrap().0, "新加坡");
        assert_eq!(place("HK", Language::En).unwrap().0, "Hong Kong");
        assert!((place("FR", Language::En).unwrap().1 - 2.552).abs() < 0.001);
        assert!(place("AU", Language::En).unwrap().2 < -20.0);
        assert!(place("ZZ", Language::En).is_none());
        assert!(place("USA", Language::En).is_none());
    }

    #[test]
    fn explicit_flags_codes_and_chinese_names_are_consistent() {
        for (name, code) in [
            ("🇯🇵", "JP"),
            ("🇭🇰香港 01", "HK"),
            ("US 01", "US"),
            ("JP-02", "JP"),
            ("【SG】 03", "SG"),
            ("香港 01", "HK"),
            ("美國", "US"),
            ("美国", "US"),
            ("日本", "JP"),
            ("台灣", "TW"),
            ("臺灣", "TW"),
            ("台湾", "TW"),
            ("🇸🇬 SG 新加坡", "SG"),
            ("IT-02", "IT"),
        ] {
            assert_eq!(hint(name).as_deref(), Some(code), "{name}");
        }
    }

    #[test]
    fn no_guess_for_addresses_words_or_conflicting_hints() {
        for name in [
            "",
            "proxy.jp",
            "US-02.EXAMPLE.NET",
            "https://JP-02",
            "192.0.2.1",
            "127.0.0.1:1080",
            "us 01",
            "AUS",
            "RUSSIA",
            "NOT-USABLE",
            "AI",
            "THIS IS FAST",
            "香港以外",
            "日本語",
            "HK02",
            "US JP",
            "🇯🇵🇺🇸",
            "🇸🇬 香港",
            "美國-台灣",
            "🇯",
            "🇿🇿",
            "10 GB",
        ] {
            assert_eq!(hint(name), None, "{name}");
        }
    }
}
