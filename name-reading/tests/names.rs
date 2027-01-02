//! What real names are read as. The two lists were measured when the rules were designed.

#[cfg(feature = "embed-ipadic")]
use name_reading::Language;
use name_reading::{Evidence, read_name};

#[cfg(feature = "embed-ipadic")]
const JAPANESE: &[&str] = &[
    "米津玄師",
    "椎名林檎",
    "東京事変",
    "中島美嘉",
    "星野源",
    "藤井風",
    "坂本龍一",
    "久石譲",
    "緑黄色社会",
    "水樹奈々",
    "安室奈美恵",
    "山下達郎",
    "大貫妙子",
    "松任谷由実",
    "玉置浩二",
    "斉藤和義",
    "井上陽水",
    "福山雅治",
    "平井堅",
    "小田和正",
    "吉田拓郎",
    "細野晴臣",
    "矢野顕子",
    "菅野祐悟",
    "梶浦由記",
    "林原",
    "相対性理論",
    "人間椅子",
    "筋肉少女帯",
    "女王蜂",
];

#[cfg(feature = "embed-ipadic")]
const CHINESE: &[&str] = &[
    "周杰伦",
    "周杰倫",
    "王菲",
    "林俊傑",
    "五月天",
    "蘇打綠",
    "鄧麗君",
    "王力宏",
    "張學友",
    "劉德華",
    "陳奕迅",
    "蔡依林",
    "孫燕姿",
    "梁靜茹",
    "張惠妹",
    "莫文蔚",
    "林憶蓮",
    "羅大佑",
    "李宗盛",
    "周華健",
    "高山峰",
    "歐陽菲菲",
    "欧阳娜娜",
    "告五人",
    "草東沒有派對",
    "南拳媽媽",
    "田馥甄",
    "江蕙",
    "伍佰",
    "万能青年旅店",
    "新裤子",
    "逃跑计划",
    "二手玫瑰",
    "朴树",
    "高林生",
    "金海心",
    "上海彩虹室内合唱团",
    "中島愛樂團",
];

fn letter(name: &str) -> String {
    read_name(name, &Evidence::default()).group
}

fn sort_tags(tags: &[&str]) -> Evidence {
    Evidence {
        sort_tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        ..Default::default()
    }
}

#[cfg(feature = "embed-ipadic")]
fn language_tag(tag: &str) -> Evidence {
    Evidence {
        languages: vec![tag.to_owned()],
        ..Default::default()
    }
}

#[cfg(feature = "embed-ipadic")]
fn song_titles(titles: usize, kana_titles: usize) -> Evidence {
    Evidence {
        titles,
        kana_titles,
        ..Default::default()
    }
}

/// The names of the list that are read as Japanese with nothing but the name to go by.
#[cfg(feature = "embed-ipadic")]
fn read_as_japanese(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .filter(|name| read_name(name, &Evidence::default()).language == Some(Language::Japanese))
        .map(|name| (*name).to_owned())
        .collect()
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn the_goal_table_holds() {
    for (name, group) in [
        ("宇多田ヒカル", "U"),
        ("椎名林檎", "S"),
        ("東京事変", "T"),
        ("フジファブリック", "F"),
        ("チャットモンチー", "C"),
        ("周杰伦", "Z"),
        ("林俊傑", "L"),
        ("The Beatles", "T"),
    ] {
        assert_eq!(letter(name), group, "{name}");
    }
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn names_alone_decide_as_measured() {
    let japanese = read_as_japanese(JAPANESE);
    assert_eq!(japanese.len(), 24, "{japanese:?}");
    // Made up to break the surname rule. It is a known miss.
    assert_eq!(read_as_japanese(CHINESE), ["中島愛樂團"]);
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn old_form_kanji_stay_japanese() {
    assert_eq!(letter("髙橋優"), "T");
    assert_eq!(letter("德永英明"), "T");
}

#[test]
fn half_width_kana_is_read_like_full_width() {
    let evidence = Evidence::default();
    assert_eq!(
        read_name("ﾌｼﾞﾌｧﾌﾞﾘｯｸ", &evidence),
        read_name("フジファブリック", &evidence)
    );
}

#[test]
fn an_undecided_name_stays_in_pinyin() {
    assert_eq!(letter("星野源"), "X");
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn song_titles_settle_an_undecided_name() {
    assert_eq!(read_name("星野源", &song_titles(10, 2)).group, "H");
    assert_eq!(read_name("王菲", &song_titles(20, 1)).group, "W");
    // It is the share that counts, however many or few songs there are.
    assert_eq!(read_name("王菲", &song_titles(100, 2)).group, "W");
    assert_eq!(read_name("星野源", &song_titles(1, 1)).group, "H");
    assert_eq!(read_name("星野源", &song_titles(0, 0)).group, "X");
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn language_tags_settle_an_undecided_name() {
    for tag in ["jpn", "ja", "Japanese", "Jpan"] {
        assert_eq!(read_name("女王蜂", &language_tag(tag)).group, "J", "{tag}");
    }
    for tag in ["zho", "chi", "zh-TW", "Hant"] {
        assert_eq!(
            read_name("中島愛樂團", &language_tag(tag)).group,
            "Z",
            "{tag}"
        );
    }
    // Han characters of no particular language, and a tie, settle nothing.
    assert_eq!(read_name("女王蜂", &language_tag("Hani")).language, None);
    assert_eq!(
        read_name("女王蜂", &language_tag("jpn; zho")).language,
        None
    );
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn an_album_follows_its_artist() {
    let by = |artist| Evidence {
        artist: Some(artist),
        ..Default::default()
    };
    assert_eq!(read_name("無罪", &by(Language::Japanese)).group, "M");
    assert_eq!(read_name("無罪", &by(Language::Chinese)).group, "W");
}

#[test]
fn a_sort_tag_wins_for_kanji_names_only() {
    assert_eq!(
        read_name("宇多田ヒカル", &sort_tags(&["Utada, Hikaru"])).sort_key,
        "utada, hikaru"
    );
    assert_eq!(
        read_name("中島美嘉", &sort_tags(&["ナカシマミカ"])).sort_key,
        "nakashimamika"
    );
    assert_eq!(read_name("周杰倫", &sort_tags(&["Chou, Jay"])).group, "C");
    assert_eq!(
        read_name("The Beatles", &sort_tags(&["Beatles, The"])).group,
        "T"
    );
}

#[test]
fn the_most_common_sort_tag_wins_and_then_the_first() {
    assert_eq!(
        read_name("椎名林檎", &sort_tags(&["B", "A", "B"])).group,
        "B"
    );
    assert_eq!(read_name("椎名林檎", &sort_tags(&["B", "A"])).group, "A");
}

#[cfg(feature = "embed-ipadic")]
#[test]
fn a_sort_tag_that_is_no_reading_is_ignored() {
    for useless in ["", "  ", "--", "椎名林檎"] {
        assert_eq!(
            read_name("椎名林檎", &sort_tags(&[useless])).group,
            "S",
            "{useless:?}"
        );
    }
}
