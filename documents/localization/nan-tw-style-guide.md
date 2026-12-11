# Rune Localization Style Guide: Taiwanese Hokkien (Tâi-gí)

> This is the **Rune** localization style guide for Taiwanese Hokkien (臺灣台語, Tâi-uân Tâi-gí; ARB locale `intl_zh_Hant_NAN.arb`). It is independently authored and expanded for Rune based on the structure and conventions of the Microsoft Localization Style Guide for Chinese (Traditional), and is not an official Microsoft publication. Where Microsoft products or examples appear in illustrative tables, they serve as reference benchmarks; apply these rules to Rune's UI, documentation, and strings.

## Table of Contents

- 1 Welcome
  - 1.1 Reference material
- 2 Rune voice (adapted from Microsoft voice)
  - 2.1 Choices that reflect Rune voice
    - 2.1.1 Flexibility
    - 2.1.2 Word choice
    - 2.1.3 Word-to-word translation
    - 2.1.4 Words and phrases to avoid
  - 2.2 Sample voice text
    - 2.2.1 Address the user to take action
    - 2.2.2 Explanatory text and providing support
    - 2.2.3 Promoting a feature
    - 2.2.4 Providing how-to guidelines
- 3 Inclusive language
  - 3.1 Avoid gender bias
  - 3.2 Accessibility
- 4 Language-specific standards
  - 4.1 Grammar, syntax and orthographic standards
    - 4.1.1 Abbreviations
    - 4.1.2 Acronyms
    - 4.1.3 Adjectives
    - 4.1.4 Articles
    - 4.1.5 Conjunctions
    - 4.1.6 Contractions
    - 4.1.7 Font localization
  - 4.2 Font strings in string table or HTML/XML
    - 4.2.1 Dynamics-specific rule for font size strings
    - 4.2.2 Localizing colloquialism, idioms, and metaphors
    - 4.2.3 Modifiers
    - 4.2.4 Nouns
    - 4.2.5 Prepositions
    - 4.2.6 Pronouns
    - 4.2.7 Punctuation
    - 4.2.8 Sentence fragments
    - 4.2.9 Singular and plural
    - 4.2.10 Spacing
    - 4.2.11 Syntax
    - 4.2.12 Verbs
- 5 Localization considerations
  - 5.1 Accessibility
  - 5.2 Applications, products, and features
  - 5.3 Trademarks
  - 5.4 Localization rules for special URLs
  - 5.5 Reference materials without translations
  - 5.6 Software considerations
    - 5.6.1 Arrow keys
    - 5.6.2 Error messages
    - 5.6.3 Keyboard shortcuts
    - 5.6.4 Keys
    - 5.6.5 Numeric keypad
    - 5.6.6 Shortcut keys
    - 5.6.7 Special scenarios
    - 5.6.8 User interface
  - 5.7 Voice video considerations
    - 5.7.1 English pronunciation
    - 5.7.2 Tone
    - 5.7.3 Video voice checklist

---

# 1 Welcome

Welcome to the **Rune** Localization Style Guide for Taiwanese Hokkien (臺灣台語 Tâi-uân Tâi-gí, also called Taiwanese, 台語 Tâi-gí or 臺灣閩南語). This guide will help you localize Rune's UI, documentation, and related content in a way that reflects Rune's voice—adapted from Microsoft's voice principles.

Before you dive in:

- Make sure you understand the key tenets of Rune's voice (adapted from Microsoft voice).
- Familiarize yourself with the recommended style references in Taiwanese.
- Confirm which written form of Taiwanese your project uses (see "Locales and scripts" below).

**Name of the language.** In product UI and language pickers, name the language 台語 (Tâi-gí). The Executive Yuan's 2022 National Language Development Report (國家語言發展報告) introduced 臺灣台語 as the preferred name, and the Ministry of Education (MOE) has renamed its dictionary and proficiency test accordingly. 臺灣閩南語 still appears in older MOE documents, including the official names of the romanization scheme and the recommended-character lists; keep those names unchanged when you cite them.

**Locales and scripts.** Taiwanese is written in three ways: Han characters (漢字 Hàn-jī), the MOE romanization Tâi-lô (臺羅 Tâi-lô), and a mix of the two (漢羅 Hàn-lô). This guide applies to two deliverables:

| Locale tag | Script | When to use |
|---|---|---|
| nan-Hant-TW | Han characters following MOE recommended characters; Tâi-lô only where this guide allows it (Hàn-lô fallback) | Default for software UI, documentation, web and marketing content |
| nan-Latn-TW-tailo | Full Tâi-lô romanization with tone diacritics | Projects that ask for a fully romanized edition, language-learning content, pronunciation aids |

- If a project asks for Pe̍h-ōe-jī (POJ, 白話字), use the tag nan-Latn-TW-pehoeji and follow POJ spelling (ch/chh, o͘, oa/oe, eng/ek, superscript ⁿ). Everything else in this guide still applies. Never mix Tâi-lô and POJ spellings in one product.
- ISO 639-3 has no separate code for Taiwanese; nan (Min Nan) covers it. Some projects use the shorter tag nan-TW (for example Mozilla's nan-tw locale for Common Voice). Use whatever tag the project's build system expects, but keep the script decision above.
- Do not deliver Simplified characters for Taiwanese.

## 1.1 Reference material

Unless this style guide or the Language Portal provides alternative instructions, use the orthography, grammar and terminology in the following publications:

**Normative references**

Adhere to these normative references. When more than one solution is possible, consult the other topics in this style guide for guidance.

1. Online Reference Materials by the Ministry of Education, R.O.C. (Taiwan):
   - Dictionary of Frequently-Used Taiwan Taigi (教育部臺灣台語常用詞辭典): https://sutian.moe.edu.tw/ — the authority for headwords, Han characters, Tâi-lô spelling and readings. When the dictionary lists several readings, use the first (main) reading.
   - Taiwan Taigi Romanization Scheme (臺灣台語羅馬字拼音方案), announced 14 October 2006 as the Taiwanese Southern Min Romanization Scheme (臺灣閩南語羅馬字拼音方案) and renamed in August 2024, and its user manual (臺灣台語羅馬字拼音方案使用手冊), revised edition August 2024: https://language.moe.gov.tw/uploads/files/17579930721182.pdf — the authority for spelling, tone marks, hyphenation, capitalization and punctuation in romanized text.
   - Taiwanese Southern Min Recommended Characters (臺灣閩南語推薦用字, 700 characters, announced in three batches from 2007; now called Taiwan Taigi Recommended Characters). The recommended characters are applied throughout the MOE dictionary, so checking the dictionary is sufficient in practice.

**Informative references**

These sources may provide supplementary and background information.

1. https://docs.microsoft.com/zh-tw/ — Chinese (Traditional, Taiwan) terminology for concepts that have no established Taiwanese term yet.
2. Online Reference Materials by the Ministry of Education, R.O.C. (Taiwan):
   - Revised Handbook of Punctuation (重訂標點符號手冊): https://language.moe.gov.tw/001/upload/files/site_content/m0001/hau/haushou.htm#suo (applies to text written in Han characters; for reference only; the rules described in this style guide have higher priority if there is a discrepancy.)
   - Taiwan Taigi Language Proficiency Certification (臺灣台語語言能力認證): https://ttg.moe.edu.tw/
3. Academic Glossaries by the National Academy for Educational Research: https://terms.naer.edu.tw/ (Mandarin terminology for technical concepts).
4. Existing open-source localization into Taiwanese:
   - Mozilla's nan-tw locale (Common Voice), translation memory: https://pontoon.mozilla.org/translation-memory/nan-tw.all-projects.tmx, and MozTW's planning notes: https://hackmd.io/@moztw/cv-taiwanese-plan (Han characters following MOE standards, with Lô-má-jī as a supplement).
   - GNU C Library locales nan_TW (Han characters) and nan_TW@latin (POJ) for day, month and AM/PM names.
5. Language tags: IANA language subtag registry, variant subtags tailo (Tâi-lô, prefix nan-Latn) and pehoeji (POJ).
6. Fonts: Iansui (芫荽), an open-source font (SIL OFL 1.1) that covers all MOE recommended Taiwanese characters and supports Tâi-lô and POJ: https://github.com/ButTaiwan/iansui
7. Community bodies whose publications document Hàn-lô and POJ practice (background only, not normative for this guide): the Taiwan Languages and Literature Society (台灣語文學會), the Taiwanese Romanization Association (台灣羅馬字協會), and the Center for Taiwanese Languages Testing at National Cheng Kung University (國立成功大學台灣語文測驗中心), which runs the General Taiwanese Proficiency Test (全民台語認證) and the POJ proficiency test (台語白話字檢定).

# 2 Rune voice (adapted from Microsoft voice)

Rune's product personality comes through in our voice and tone—what we say and how we say it. Inspired by Microsoft's Fluent design and voice principles, Rune's user experience hinges on crisp simplicity.

Three principles form the foundation of our voice:

- **Warm and relaxed:** We're natural. Less formal, more grounded in honest conversations. Occasionally, we're fun. (We know when to celebrate.)
- **Crisp and clear:** We're to the point. We write for scanning first, reading second. We make it simple above all.
- **Ready to lend a hand:** We show users we're on their side. We anticipate their real needs and offer helpful information at just the right time.

Rune's voice targets a broad set of listeners and users, from audiophiles and power users to casual listeners. Although content might be different for different audiences, the core voice principles are the same. However, keeping the audience in mind is essential: use technical terms where precision is needed, and use common, everyday words for general consumer UI.

These key elements of Rune's voice extend across Rune content for all language locales. For each language, the specific choices in style and tone that produce this voice are different.

## 2.1 Choices that reflect Rune voice

Translating into Taiwanese in a way that reflects Rune's voice means choosing words and grammatical structures that reflect the same style as the source text. It also means considering the needs of the audience and the intent of the text.

The general style should be clear, friendly and concise. Use language that resembles conversation observed in everyday settings as opposed to the formal, technical language that is often used for technical and commercial content. For Taiwanese this has a specific meaning: write Taiwanese, not Mandarin read aloud in Taiwanese. A string that uses Mandarin function words (不, 在, 給, 這裡, 什麼) reads as Mandarin to a Taiwanese speaker, even if each character has a Taiwanese reading. See 2.1.4.

When you are localizing source text written in Rune's voice, feel free to choose words that aren't standard translations if you think that's the best way to stay true to the intent of the source text.

Because Rune's voice uses a more conversational style, literally translating the source text may produce target text that is not relevant to customers. To guide your translation, consider the intent of the text and what the customer needs to know to successfully complete the task.

The end users are of all ages and genders. Do not use any term or expression that is discriminating. Wording and tone in the translated text should not be discriminating against gender, age, race, ethnic group, occupation, religion, political belief, political party, national origin, geography, the rich, the poor, as well as the disabled.

Taiwanese has no everyday honorific second-person pronoun like Mandarin 您. The MOE dictionary records a polite use of 咱 (lán) for "you" (請問咱貴姓？), but in product text 咱 reads as inclusive "we", so don't use it for "you". Always use 你 (lí) for "you" (singular) and 恁 (lín) for "you" (plural). Never write 您 in Taiwanese text. Politeness comes from 請 (tshiánn), from polite question forms with 敢 (kám) (see 2.2.1), and from a friendly, helpful tone.

Example:

| English | Translation |
|---|---|
| You are now connected to the Internet. | 你已經連線到網路矣。<br>Lí í-king liân-suànn kàu bāng-lōo--ah. |

### 2.1.1 Flexibility

It's important for translators to modify or re-write translated strings so that they are more appropriate and natural to Taiwanese customers. To do so, try to understand the whole intention of the sentences, paragraphs, and pages, and then re-write just like you are writing the contents yourselves in Taiwanese. It will make the contents more natural for Taiwanese users. Sometimes, you may need to remove any unnecessary contents.

| English example | Taiwanese example |
|---|---|
| Meet Windows. | 來熟似 Windows<br>Lâi si̍k-sāi Windows |

### 2.1.2 Word choice

**Terminology**

Use approved terminology from the Language Portal where applicable, for example for key terms, technical terms, and product names. Where no Taiwanese entry exists, use the Chinese (Traditional, Taiwan) term to identify the concept, then check the MOE dictionary for the Taiwanese word and characters. Many technical terms are shared with Mandarin and are simply read in Taiwanese (檔案 tóng-àn, 設定 siat-tīng, 網路 bāng-lōo). Keep these shared terms; do not invent purist coinages.

**Short word forms and everyday words**

Source text written in US English following Rune's voice prefers the short, simple words spoken in everyday conversations. In English, shorter words are generally friendlier and less formal. Short words also save space on screen and are easier to read quickly. Precise, well-chosen words add clarity, but it is important to be intentional about using everyday words that customers are accustomed to.

| en-US source term | Taiwanese word | Taiwanese word usage |
|---|---|---|
| PC | 電腦 (tiān-náu) | OK to use when talking about "personal computer." For example, use "你的電腦" instead of "你的 PC." |
| Customer service | 客服 (kheh-ho̍k) | Use 客服 instead of 客戶服務 |
| Mobile phone | 手機仔 (tshiú-ki-á) | Use the everyday form 手機仔 in consumer content; 手機 is fine where space is tight. |
| Find | 揣 (tshuē) | Use 揣 instead of 找 (找 is Mandarin usage). |

### 2.1.3 Word-to-word translation

To achieve a fluent translation, word-to-word translation should be avoided. If texts are translated directly without overall understanding of the paragraph or the page, the contents will not be natural and even ridiculous. And our customers will not come again.

Strict word-to-word translation would make the tone stiff and unnatural. Thus, it is paramount to check the source text in the live pages in order to avoid translating simply a list of strings without context. The text may be split into different sentences if necessary, simplified. Sometimes you can omit descriptors to make the text snappier.

Word-to-word translation from a Mandarin (zh-TW) string is a second risk specific to Taiwanese. Do not translate from the zh-TW string by swapping characters; translate the intent of the source.

| English text | Correct Taiwanese translation | Incorrect Taiwanese translation |
|---|---|---|
| For surfing the web with lightning speed … | 若欲緊緊仔看網頁 … | 為著欲佇網頁頂懸緊緊衝浪 … |
| Your life, connected through the cloud | 透過雲端連結你的生活 | 你的生活，透過雲端連結 |
| ...is configured to run... | ...是設定來執行... | ...執行設定... |

### 2.1.4 Words and phrases to avoid

Rune's voice avoids an unnecessarily formal tone. For Taiwanese, two kinds of words should be avoided: unnecessarily formal or literary wording, and Mandarin words and grammar written with Taiwanese readings. Words or phrases to avoid and their equivalent words or phrases expressed in Rune's voice are provided below. Use 請 (tshiánn) as necessary to make the sentence more understandable. Use 你 (lí) for "you" (singular) and 恁 (lín) for "you" (plural); never use 您 or 你們.

| en-US source | Taiwanese old word/phrase | Taiwanese new word/phrase |
|---|---|---|
| Don't need to | 毋需 / 不須 | 免 (bián) |
| not | 不 | 毋 (m̄) / 無 (bô) / 袂 (bē), depending on meaning |
| can't | 不能 | 袂當 (bē-tàng) |
| at, in | 在 | 佇 (tī) |
| give, let | 給 | 予 (hōo) |
| here / there | 這裡 / 那裡 | 遮 (tsia) / 遐 (hia) |
| what | 什麼 | 啥物 (siánn-mih) |
| how | 怎麼 | 按怎 (án-tsuánn) |
| want to | 要 | 欲 (beh) |
| very | 很 | 真 (tsin) |
| and, with | 和 / 跟 | 佮 (kah) |
| he, she, it | 他 / 她 / 它 | 伊 (i) |
| we (including the user) | 我們 | 咱 (lán) |
| (completed action) …了 | 已經…了 | 已經…矣 (--ah, neutral tone) |

## 2.2 Sample voice text

The source and target phrase samples in the following sections illustrate the intent of Rune's voice (adapted from Microsoft voice).

### 2.2.1 Address the user to take action

In most cases, adding 請 (tshiánn) before imperative verbs will make the voice more polite and the meaning clearer. For example, translating "Input password" into "請輸入密碼" (tshiánn su-ji̍p bi̍t-bé) is much better than "輸入密碼". For yes/no questions, use the question adverb 敢 (kám) before the verb; it is the natural, polite way to ask in Taiwanese.

| US English | Taiwanese target | Explanation |
|---|---|---|
| The password isn't correct, so try again. Passwords are case-sensitive. | 密碼毋著，請閣試一擺。密碼有分大細寫。 | The user has entered an incorrect password so provide the user with a short and friendly message with the action to try again. |
| This product key didn't work. Check it and try again. | 這个產品金鑰無效，請檢查看覓，才閣試一擺。 | The user has entered incorrect product key. The message casually and politely asks the user to check it and try again. |
| All ready to go | 攏準備好勢矣 | Casual and short message to inform user that setup has completed, ready to start using the system. |
| Would you like to continue? | 你敢欲繼續? | Use of 敢 (kám) and the second person pronoun 你 to politely ask the user if they would like to continue. |
| Give your PC a name—any name you want. If you want to change the background color, turn high contrast off in PC settings. | 替你的電腦號一个你佮意的名。若欲改背景色，請佇 [電腦設定] 共高對比關掉。 | Address the user directly using second person pronoun to take the necessary action. 共 (kā) marks the object of the action. |

### 2.2.2 Explanatory text and providing support

| US English | Taiwanese target | Explanation |
|---|---|---|
| The updates are installed, but Windows 10 Setup needs to restart for them to work. After it restarts, we'll keep going from where we left off. | 更新已經安裝好矣，毋過 Windows 10 安裝程式愛重新啟動，遮的更新才會當運作。重新啟動了後，阮會對拄才停的所在繼續。 | The language is natural, the way people talk. In this case voice is reassuring, letting the user know that we're doing the work. Use of "we" provides a more personal feel. When "we" refers to the product or company and not to the user, use 阮 (guán, exclusive "we"), not 咱 (lán, inclusive "we"). |
| If you restart now, you and any other people using this PC could lose unsaved work. | 若這馬重新啟動，你佮其他當咧用這台電腦的人，可能會失去猶未儲存的工作。 | Voice is clear and natural informing the user what will happen if this action is taken. |
| This document will be automatically moved to the right library and folder after you correct invalid or missing properties. | 你共無效抑是欠缺的屬性改正了後，這份文件會自動徙去正確的文件庫佮資料夾。 | Voice talks to the user informatively and directly on the action that will be taken. |
| Something bad happened! Unable to locate downloaded files to create your bootable USB flash drive. | 出問題矣!揣無下載的檔案，無法度建立會當開機的 USB 隨身碟。 | Without complexity and using short sentences inform the user what has happened. |

### 2.2.3 Promoting a feature

| US English | Taiwanese target | Explanation |
|---|---|---|
| Picture password is a new way to help you protect your touchscreen PC. You choose the picture—and the gestures you use with it—to create a password that's uniquely yours. | 圖片密碼是一種新方法，會當保護你有觸控螢幕的電腦。你家己揀圖片，閣揀欲配合圖片用的手勢，就會當建立專屬你的密碼。 | Avoid use of the Chinese dash and replace it with colons, commas or parentheses instead. You can also start a new sentence. |
| Let apps give you personalized content based on your PC's location, name, account picture, and other domain info. | 予應用程式根據你電腦的位置、名稱、帳號圖片佮其他網域資訊，提供你個人化的內容。 | Promoting the use of apps. Depending on the context of the string we can add some more familiarity to the text by using everyday words for e.g. PC |

### 2.2.4 Providing how-to guidelines

| US English | Taiwanese target | Explanation |
|---|---|---|
| To go back and save your work, click Cancel and finish what you need to. | 若欲轉去儲存你的工作，請揤一下 [取消]，共你需要做的工作做予好。 | Short and clear action using second person pronoun. |
| To confirm your current picture password, just watch the replay and trace the example gestures shown on your picture. | 若欲確認你這馬的圖片密碼，只要看重播，綴你圖片頂懸顯示的範例手勢畫一擺就好。 | Voice is simple and natural. The user isn't overloaded with information; we tell them only what they need to know to make a decision. |
| It's time to enter the product key. When you connect to the Internet, we'll activate Windows for you. | 這馬請輸入產品金鑰。你連線到網路的時，阮會替你啟用 Windows。 | Speak to the user directly and naturally using second person pronoun "you" on clear actions to enter the product key. |

# 3 Inclusive language

Rune reaches listeners around the globe, so it's critical that all our communications are inclusive and diverse. These guidelines provide examples on how to use inclusive language and avoid habits that may unintentionally lead to marginalization, offense, misrepresentation, or the perpetuation of stereotypes.

**General guidelines**

**Comply with local language laws.** This includes the National Languages Development Act (國家語言發展法), which gives Taiwanese, Hakka, the Indigenous languages, Matsu and Taiwan Sign Language equal status. Do not describe Taiwanese as a dialect (方言) of Mandarin in product text.

**Use plain language.** Use straightforward, concrete, and familiar words. Plain and accessible language will help people of all learning levels and abilities. Some examples include using a two-syllable word over a three-syllable word or several clear words instead of one complicated term or concept. Prefer everyday spoken Taiwanese to literary (文讀) or classical wording.

**Be mindful when you refer to various parts of the world.** If you name cities, countries, or regions in examples, make sure they're not politically disputed. In examples that refer to several regions, use equivalent references—for example, don't mix countries with states or continents.

**In text and images, represent diverse perspectives and circumstances.** Depict a variety of people from all walks of life participating fully in activities. Show people in a wide variety of professions, educational settings, locales, and economic settings.

**Don't generalize or stereotype people by region, culture, age, or gender, not even if the stereotype is positive.** For example, when representing job roles, choose names that reflect a variety of gender identities and cultural backgrounds. Do not associate Taiwanese with any one region, age group or social class.

**Don't use profane or derogatory terms.**

**Don't use slang that could be considered cultural appropriation.**

**Don't use terms that may carry unconscious racial bias or terms associated with military actions, politics, or controversial historical events and eras.**

| Use this (English) | Not this (English) | Use this (Taiwanese) | Not this (Taiwanese) |
|---|---|---|---|
| primary/subordinate | master/slave | 主要/次要 | 主/從; 主/從屬 |
| blocklist/allowlist | blacklist/whitelist | 封鎖清單/允許清單 | 烏名單/白名單 |
| perimeter network | demilitarized zone (DMZ) | 周邊網路 | 非軍事區 (DMZ) |
| stop responding | hang | 停止回應 | 死當 |
| colleagues; everyone; all | guys; ladies and gentlemen | 同事; 逐家 (ta̍k-ke); 大家 | 兄弟仔; 各位先生小姐 |
| parent | mother or father | 家長 | 老爸抑是老母 |
| migrant worker | foreign labor | 移工 | 外勞 |
| foreigner; person from another country | (derogatory slang for Westerners) | 外國人 (guā-kok-lâng) | 阿兜仔 |
| Indigenous person | (derogatory term for Indigenous people) | 原住民 (guân-tsū-bîn) | 番仔 |

## 3.1 Avoid gender bias

Use gender-neutral alternatives for common terms. Avoid the use of compounds containing gender-specific terms, such as 查埔 (tsa-poo, male) and 查某 (tsa-bóo, female), unless gender is relevant.

The table below contains examples of gender-biased words or compounds that should be avoided in Taiwanese and the alternative that should be used to promote gender-inclusivity.

| Use this | Not this | Comments |
|---|---|---|
| 外行人 | 門外漢 | Avoid making generic references |
| 銷售員 | 查埔/查某銷售員 | Avoid specifically indicating gender |
| 頭家 (thâu-ke) | 頭家娘 | Use 頭家 for an owner or boss of any gender. 頭家娘 means "the boss's wife" or "proprietress." |
| 配偶 (phuè-ngóo) | 牽手 (khan-tshiú); 翁 / 某 (ang / bóo) | Use 配偶 for "spouse" or "partner" when the gender is unknown. In the MOE dictionary 牽手 means "wife", like 某; 翁 means "husband". |
| 總體 | 母體 | The difference is in the female prefix. |

When presenting generalization, use collective or plural forms (for example, 人員, 逐家, 大家, 逐个人 etc.)

Taiwanese has an advantage here: its third person pronoun 伊 (i, he/she/it) and its plural 𪜶 (in, they/their) are gender-neutral in both speech and writing. Don't write the Mandarin characters 他/她, 他們/她們, 他的/她的 in Taiwanese text. Even with neutral pronouns, avoid overusing them in generic references. Instead:

- Rewrite to use the second person (你) or the neutral third person (伊, 𪜶).
- Omit the pronoun or use a determiner instead (for example, 這份文件 instead of 伊的文件).
- Refer to a person's role (讀者 (reader), 員工 (employee), 人客 (lâng-kheh, customer), or 客戶 (client)).
- Use 人員 or 個人.

| Use this (English) | Not this (English) | Use this (Taiwanese) | Not this (Taiwanese) |
|---|---|---|---|
| A user with the appropriate rights can set other users' passwords. | If the user has the appropriate rights, he can set other users' passwords. | 若使用者有適當的權限，就會當設定其他使用者的密碼。 | 若使用者有適當的權限，他就會當設定其他使用者的密碼。 |
| Developers need access to servers in their development environments, but they don't need access to the servers in Azure. | A developer needs access to servers in his development environment, but he doesn't need access to the servers in Azure. | 開發人員需要存取𪜶開發環境內底的伺服器，毋過無需要存取 Azure 內底的伺服器。 | 開發人員需要存取他的開發環境內底的伺服器，毋過他無需要存取 Azure 內底的伺服器。 |
| When the author opens the document …. | When the author opens her document …. | 作者拍開文件的時… | 作者拍開她的文件的時… |

**When you're writing about a real person, use the pronouns that the person prefers.** In Taiwanese this is normally 伊 (i) for everyone; in Tâi-lô it is always i. If a person's own published Taiwanese text uses another form, follow it.

**Note:** Gender-neutral language should be used in new products and content going forward, but it's acceptable that we don't update all existing or legacy material.

## 3.2 Accessibility

Rune is built to empower everyone, including people with disabilities, to enjoy and manage their music effortlessly.

**Focus on people, not disabilities.** Don't use words that imply pity, such as 患有, 受… 之苦 or 可憐 (khó-liân). The preferred option is not to mention a disability unless it's relevant. Several everyday Taiwanese words for disabilities are blunt or pejorative; don't use them in product text.

| Use this (English) | Not this (English) | Use this (Taiwanese) | Not this (Taiwanese) |
|---|---|---|---|
| person with a disability | handicapped; the disabled | 身心障礙者 | 殘障人士; 殘廢 |
| person without a disability | normal person; healthy person | 非身心障礙者 | 正常人; 健全人士; 健康人士 |
| person with hearing loss; person with deafness | hearing impaired | 聽障者 | 臭耳聾 |
| person who is blind; person with low vision | (blunt everyday term) | 視障者 | 青盲 |
| person with a speech disability | (blunt everyday term) | 語言障礙者 | 啞口 |
| quick check; confidence check | sanity check | 快速檢查; 信賴度檢查 | 健全性檢查 |

**Use generic verbs that apply to all input methods and devices.** In procedures and instructions, avoid verbs that don't make sense with alternative input methods used for accessibility.

| Use this (English) | Not this (English) | Use this (Taiwanese) | Not this (Taiwanese) |
|---|---|---|---|
| Select | Click | 選取 (suán-tshú) | 揤一下 (tshi̍h--tsi̍t-ē) |

This applies to text you write or rewrite. When the English source says "Click", translate it as 揤一下, as the examples in this guide do.

**Keep paragraphs short and sentence structure simple—aim for one verb per sentence.** Read text aloud and imagine it spoken by a screen reader. Be aware that most screen readers read Han characters with Mandarin pronunciation; see 5.1.

**Spell out words like and, plus, and about.** Screen readers can misread text that uses special characters like the ampersand (&), plus sign (+), and tilde (~).

| Use this | Not this |
|---|---|
| 請揤加號 | 請揤 + |

# 4 Language-specific standards

This part of the style guide contains information and guidelines specific to Taiwanese. Rules stated for Han characters apply to the nan-Hant-TW locale (including Hàn-lô text). Rules marked "Tâi-lô" apply to the fully romanized nan-Latn-TW-tailo locale and to any romanized words inside Hàn-lô text.

## 4.1 Grammar, syntax and orthographic standards

This section includes information on how to apply the general language and syntax rules to Rune's UI, online content, and documentation.

**Which characters to use.** Write every Taiwanese word with the character the MOE dictionary uses (the MOE recommended characters). Do not use characters chosen only for their Mandarin sound, and do not use non-standard characters that are common online (see 4.2.2). Examples: 毋 (m̄, not), 袂 (bē, cannot), 佇 (tī, at), 揣 (tshuē, find), 揤 (tshi̍h, press), 个 (ê, measure word), 的 (ê, possessive), 矣 (--ah, completed action; always neutral tone), 咧 (teh, ongoing action), 遮 (tsia, here), 遐 (hia, there).

**When to write Tâi-lô in nan-Hant-TW (Hàn-lô).** Write a word in Tâi-lô inside Han text only when:

- the MOE dictionary has no Han characters for it, or
- the MOE character cannot be displayed by the product's fonts (see 4.1.7), or
- Han characters would be ambiguous in that context and the reading matters (for example, in a pronunciation aid).

Don't use Tâi-lô as a style choice in nan-Hant-TW. Follow the MOE Tâi-lô spelling for every romanized word.

**Tâi-lô spelling basics** (from the MOE romanization manual, 2024 edition):

- Join the syllables of one word with a hyphen: 學校 ha̍k-hāu. Separate words with a space.
- Mark a neutral-tone (輕聲) syllable with a double hyphen before it, and keep the original tone mark: 後--日 āu--ji̍t, 走--出去 tsáu--tshut-khì.
- Capitalize the first letter of a sentence, and of personal names, place names and organization names: Tâi-pak, Kàu-io̍k-pōo. Do not capitalize month or weekday names: pài-it.
- Tone 1 and tone 4 have no mark. Tone 2 á, tone 3 à, tone 5 â, tone 7 ā, tone 8 a̍ (vertical line above). Tone 6 and tone 9 marks are optional and aren't used in product text.
- Write each syllable with its citation tone (本調), as the MOE dictionary spells it, not with the changed tone it takes in connected speech (變調).
- Write nasal vowels with nn (ann, inn). The superscript ⁿ is the traditional (POJ-style) form; do not use it in Tâi-lô.
- Place the tone mark on the vowel in this order of priority: a > oo > e, o > i, u (ài, iô, iû, uī); on m or ng when it is the vowel (m̄, n̂g).

### 4.1.1 Abbreviations

**Common abbreviations**

You might need to abbreviate some words in the UI (mainly buttons or options names) due to lack of space. This can be done in the following ways:

Taiwanese words do not generally use abbreviations. When dealing with English abbreviations, please apply the following general rules:

- Use of abbreviation is based on English source text.
- Don't add spaces inside an abbreviation.
- If an abbreviation already contains a space in the source, make it a non-breaking space (Ctrl+Shift+空白鍵) to avoid having one letter move to the beginning of the next line.
- English abbreviation of months and days of the week are as follows:

  Month: Jan, Feb, Mar, Apr, May, Jun, Jul, Aug, Sep, Oct, Nov, Dec

  Days of the week: Mon, Tue, Wed, Thu, Fri, Sat, Sun

- Do not abbreviate Tâi-lô words, and do not drop tone marks or hyphens to save space.

List of common abbreviations:

| Expression | Acceptable abbreviation |
|---|---|
| Mon, Tue, Wed, Thu, Fri, Sat, Sun | Han characters: 一、二、三、四、五、六、日 (full forms: 拜一 … 拜六, 禮拜日)<br>Tâi-lô: no abbreviation; write pài-it, pài-jī, pài-sann, pài-sì, pài-gōo, pài-la̍k, lé-pài-ji̍t |
| Jan … Dec | Han characters: 1 月 … 12 月 (read it-gue̍h … tsa̍p-jī-gue̍h)<br>Tâi-lô: 1 gue̍h … 12 gue̍h |

Don't use 正月 (tsiann--gue̍h) for January; it refers to the first month of the lunar calendar.

Don't abbreviate such words as follows:

- Do not abbreviate Microsoft as MS when Microsoft is a part of product names.
- Do not abbreviate Visual Studio as VS in product names.
- Do not abbreviate operating system names.

### 4.1.2 Acronyms

Acronyms are words made up of the initial letters of major parts of a compound term. Some well-known examples are WYSIWYG (What You See Is What You Get), DNS (Domain Name Server) or HTML (Hypertext Markup Language).

Taiwanese words do not generally use acronyms. When dealing with English acronyms, please apply the following general rules:

- If an acronym is used alone, please leave it as it is. (Don't add the full name even if the full name is well known.)
- If an acronym goes after a full name, please follow the format: Taiwanese (English acronym)

Example:

| English Text | Error Example | Correct Example |
|---|---|---|
| HID | 人性化介面裝置 (HID) | HID |
| Human Interface Device, HID | HID，人性化介面裝置 | 人性化介面裝置 (HID) |
| Human Interface Device, HID | 人性化介面裝置 (Human Interface Device，HID) | 人性化介面裝置 (HID) |

- If an acronym is used in a title, do not write the full spelling of the acronym.
- Acronym letters should be all uppercased unless the source text uses lowercase officially (like "IPv4") or otherwise specified in the Language Portal.
- If "s" is added at the end of an English acronym, meaning plural, "s" should be dropped when localizing into Taiwanese.

Example:

| English Text | Error Example | Correction |
|---|---|---|
| several IFSs | 幾若个 IFSs | 幾若个 IFS |
| three OEMs | 3 間 OEMs | 3 間 OEM |

**Localized acronyms**

Here are some commonly translated acronyms.

Example:

| Source text | Target |
|---|---|
| AM | 頂晡 (tíng-poo) |
| PM | 下晡 (ē-poo) |
| ID | 識別碼 |

頂晡 and 下晡 mean "morning" and "afternoon"; 下晡 sounds odd for late evening times. Prefer the 24-hour clock in UI (for example 21:30), and use 頂晡/下晡 only where a 12-hour format is required.

**Unlocalized acronyms**

Here are some commonly unlocalized acronyms.

Example:

| Source Text | Target |
|---|---|
| HDMI | HDMI |
| MB | MB |
| GB | GB |

### 4.1.3 Adjectives

**Possessive adjectives**

The frequent use of possessives is a feature of English language. However in Taiwanese, avoid translating every possessive adjective, even if it is present in English. Taiwanese also often puts the pronoun directly before the noun without 的 (ê) for people, places and groups that belong to someone: 阮公司 (guán kong-si, our company), 恁組織 (lín tsoo-tsit, your organization).

Example:

| Source | Preferred Target | Avoid |
|---|---|---|
| Your organization may customize your My Site or limit the changes you can make to it—for more information, see the person who manages My Sites for your organization. | (+) 恁組織會當自訂「我的網站」，抑是限制你會當做的變更；若欲知影詳細，請問組織內底管理「我的網站」的人。 | (-) 你的組織會當自訂你的「我的網站」，抑是限制你會當對伊做的變更；若欲知影詳細，請問你的組織內底管理你的「我的網站」的人。 |

Also, avoid using too many 的 in a sentence. If the meaning is not affected, omit 的 for readability.

Example:

| Source | Preferred target | Avoid |
|---|---|---|
| The BTSLIBinterop.jar file is generated by the EnterpriseOne system by following the instructions included in the Installation Guide for the adapters. | (+) BTSLIBinterop.jar 檔案是照配接器《安裝指南》內底的指示，由 EnterpriseOne 系統產生。 | (-) BTSLIBinterop.jar 檔案是照配接器的《安裝指南》內底的指示，由 EnterpriseOne 系統所產生的。 |

In most situations, any verbose 的 can be left out by syntactic approaches. Unlike Chinese (Traditional), do not use the literary 之 to replace a second 的 in everyday UI text; it sounds bookish when read in Taiwanese. Rephrase instead. 之 is acceptable in legal text and fixed terms.

Example:

| Source | Preferred target | Avoid |
|---|---|---|
| Add a page to My Content on your My Site. | (+) 佇「我的網站」新增網頁到「我的內容」。 | (-) 新增網頁到「我的網站」頂懸的「我的內容」。<br>(-) 新增網頁至「我的網站」上之「我的內容」。 |

### 4.1.4 Articles

For most cases, there is no need to translate articles into Taiwanese for fluency and conciseness.

But if it is important to emphasize the noun so that the reader does not get confused, then it is suggested to translate the articles, usually as 一个 (tsi̍t ê) or 一組 (tsi̍t tsoo).

Example:

| Source | Preferred Target | Avoid | Comment |
|---|---|---|---|
| Alternatively, you can create a new permission level to contain a specific set of permissions that you specify. | (+) 你嘛會當建立一个新的權限等級，予伊包含你指定的一組特定權限。 | (-) 你嘛會當建立新的權限等級，予伊包含你指定的特定權限組。 | 特定權限組 might mislead the readers to think there are "more than one set of permissions". Therefore, "a" is translated. |

**Unlocalized feature names**

Rune product names, third-party product names, and non-translated feature names are used without definite or indefinite articles in English. In Taiwanese, we use the same names as English.

**Localized feature names**

Do not contain any article in translated feature names.

**Articles for English borrowed terms**

When faced with an English loan word used in Rune or related software, consider the following options:

- **Motivation:** Does the English word have any formally motivated features that would allow a straightforward integration into Taiwanese (for example, a measure word that fits it naturally)?
- **Analogy:** Is there an equivalent Taiwanese term whose measure word could be used?
- **Frequency:** Is the term used in other technical documentation? If so, what measure word is used most often?

The internet may be a helpful reference here. Many English loan words already exist in spoken Taiwanese through Japanese (for example, 巴士 bá-suh). For software terms, use the English spelling or the zh-TW term rather than an old Japanese-era loan word, unless the Language Portal says otherwise.

Always consult the Language Portal to confirm the use of a new loan word and its proper measure word to avoid inconsistencies.

### 4.1.5 Conjunctions

In Rune's en-US source voice, use of conjunctions is another way to help convey a conversational tone. Starting a sentence with a conjunction can be used to convey an informal tone and style.

For Taiwanese, it is the same as for en-US. Depending on the choice of conjunctions, tones can be changed from formal to conversational. For example, 「若」(nā) sounds more conversational than 「假使」(ká-sú) or 「倘若」, and 「毋過」(m̄-koh) more conversational than 「然而」.

| English source text | Taiwanese old use of conjunctions | Taiwanese new use of conjunctions |
|---|---|---|
| If you need to convert the database, do one of the following: | 假使需要轉換資料庫，請執行下列其中一个動作: | 若需要轉換資料庫，請做下面其中一項: |
| …, but you can still save it. | …，然而你仍然會當儲存。 | …，毋過你猶是會當儲存。 |

### 4.1.6 Contractions

In Rune's en-US source voice, the use of contractions helps to convey a conversational tone and are used whenever possible. Spoken Taiwanese has many contracted (合音) forms, and the MOE dictionary writes several of them with their own characters. Use these contracted forms where the source is conversational.

| English source text | Taiwanese long form | Taiwanese contracted form |
|---|---|---|
| Don't … | 毋愛 (m̄-ài) | 莫 (mài) |
| who | 啥物人 (siánn-mih lâng) | 啥人 (siánn-lâng; in speech often siáng) |
| here | 這搭 (tsit-tah) | 遮 (tsia) |
| there | 彼搭 (hit-tah) | 遐 (hia) |
| Wait a moment | 等一下 (tán--tsi̍t-ē) | 等咧 (tán--leh) |

### 4.1.7 Font localization

**Dealing with Bold and Italic style**

- Bold and Italic style should be avoided for Han characters. For example, Italic style should be removed for a localized book name and 《》 must be used to quote the book name:

  Eng: For more information, see *Office 365 Migration Guide*.
  Wrong: 若欲知影較濟資訊，請看*《Office 365 移轉指南》*。
  Correct: 若欲知影較濟資訊，請看《Office 365 移轉指南》。

- Tâi-lô: avoid italics as well. Tone marks such as the tone 8 line (a̍) and combining marks render poorly in synthesized italics. In fully romanized text, put titles in double quotation marks instead of italics.

Exception:

Bold style for headings should be kept as-is.

| Source | Taiwanese | Notes |
|---|---|---|
| **Heading 1**<br>Paragraph Text Paragraph Text Paragraph Text Paragraph Text<br>**Heading 2**<br>Paragraph Text Paragraph Text Paragraph Text Paragraph Text | **標題 1**<br>段落文字段落文字段落文字段落文字<br>**標題 2**<br>段落文字段落文字段落文字段落文字 | Bold headings should be kept as-is. |

Bold style for emphasis purpose in strings should be kept as-is.

Example:

Eng: The user can't be removed **once** all other users are removed.
Wrong: 移除所有其他使用者進前，「袂當」移除這个使用者。
Correct: 移除所有其他使用者進前，**袂當**移除這个使用者。

- Bold style for user input should be kept as-is.

  Eng: Type **a:\setup**
  Wrong: 輸入a:\setup
  Correct: 輸入 **a:\setup**

- Italic style for placeholders should be replaced with BOLD style.

  Eng: Type *password*
  Wrong: 輸入*密碼*
  Correct: 輸入**密碼**

- For UI terms in documentation and online help, move the UI out of the `<bold>`, `<italic>` or `<ui>` tags, and enclose it with half-width square brackets ([ ]). For example:

  Eng: Click **Open** to open it.
  Wrong: 揤一下 **[拍開]** 共伊拍開。
  Correct: 揤一下 [拍開] 共伊拍開。

Exception:

- Placeholder in UI, which will be replaced by actual text or text input by user in runtime. In such case, replace Italic style with Bold style per previous instruction. For example:

  Eng: If your server is located, the **Log on to *<YourServerName>*** page is displayed.
  Wrong: 若揣著你的伺服器，就會出現 [登入*<你的伺服器名稱>* 頁面]。
  Correct: 若揣著你的伺服器，就會出現 [登入**<你的伺服器名稱>** 頁面]。

**Tone marks, character encoding and missing characters**

- Save all Taiwanese text as Unicode, normalized to NFC. Precomposed letters exist for most tone marks (á, à, â, ā); the tone 8 mark is always a combining character, U+030D COMBINING VERTICAL LINE ABOVE (a̍ = a + U+030D). In POJ, o͘ is o + U+0358 COMBINING DOT ABOVE RIGHT. Never substitute look-alike characters (apostrophes, the modifier letter ˈ, or a dot below) for these marks.
- Use tone diacritics in all user-visible Tâi-lô. Numeric tone notation (tong1, to̍k → tok8) is allowed only where the text must be plain ASCII, such as identifiers, file names and URLs.
- Some MOE recommended characters are outside the Basic Multilingual Plane, for example 𠢕 (gâu, capable; CJK Extension B), 𤆬 (tshuā, lead; Extension B), 𪜶 (in, they; Extension C) and 𫝛 (siāng, same; Extension D). Where the meaning allows, prefer 仝 (kāng, same), which is in the Basic Multilingual Plane. Many UI fonts, including Microsoft JhengHei, do not fully cover these blocks. Before using such a character in UI, check that it renders on every target platform. If it doesn't, rephrase (for example, repeat the noun, such as 使用者, instead of 𪜶), or write that word in Tâi-lô (Hàn-lô). Never replace the character with an unrelated character that only sounds similar.
- Fully romanized text and Hàn-lô text need fonts whose combining marks are positioned correctly. Test every new font with a sample that contains o̍, a̍h, m̄, n̂g, ê and tsi̍t before sign-off.

## 4.2 Font strings in string table or HTML/XML

- If you're instructed to use a specific font in translation, follow the instructions.
- nan-Hant-TW: follow the Chinese (Traditional) font rules. If the resource ID doesn't contain "font-family" (or "fontfamily") and there is only one font in the source string, replace it with the Microsoft JhengHei UI font. For example, Segoe UI => Microsoft JhengHei UI.

  Exception: Segoe UI Semilight => Microsoft JhengHei UI Semilight

- nan-Hant-TW: if the resource ID contains "font-family" (or "fontfamily") or two or more fonts are used in the source string, add Microsoft JhengHei UI, Microsoft JhengHei, 新細明體 in front of the English fonts and leave English fonts unchanged. For example, Segoe UI, Verdana, Tahoma, Arial => Microsoft JhengHei UI, Microsoft JhengHei, 新細明體, Segoe UI, Verdana, Tahoma, Arial. Except in the following cases:

  Replace console fonts (Consolas, Lucida Console) with "細明體".

- nan-Hant-TW: for the Windows binaries listed below:
  - if the source string is Font-family and contains Segoe font (Segoe UI, Segoe UI Light etc), add "Microsoft JhengHei, 新細明體" in front of English fonts;
  - if the source string is Font-family and only contains legacy font (Tahoma, MS Shell Dlg etc), add "新細明體" in front of the English;
  - if the source string is NOT Font-family, put Microsoft JhengHei in translation for Segoe font and put 新細明體 in translation for legacy font.

  ieframe.dll.mui, ehres.dll.mui, omdproject.dll.mui, printui.dll.mui, ps5ui.dll.mui, pscript5.dll.mui, mshtmler.dll.mui, calc.exe.mui, apds.dll.mui, microsoft.powershell.gpowershell.resources.dll, fms.dll.mui, upgres.dll.mui, getuname.dll.mui, shwebsvc.dll.mui

- nan-Latn-TW-tailo: keep the Latin fonts of the source string unchanged, but confirm that the font positions Tâi-lô combining marks correctly (see 4.1.7). Don't add Chinese fonts to a fully romanized locale.
- For web and document content that needs MOE recommended characters outside the BMP or Tâi-lô in Han text, you may add a font that covers them at the end of the font stack (for example, the open-source Iansui font). Note that Iansui has a handwritten style; use it as a fallback only, not as the main UI font.

For an updated string, keep font unchanged unless to correct font name.

**Font size strings**

| Source | Target |
|---|---|
| Equal or less than 8 (pt.) | 9pt |
| Equal or greater than 9 | Source (no change) |

Tâi-lô text with stacked diacritics is hard to read below 9pt; apply the same minimum size to nan-Latn-TW-tailo.

### 4.2.1 Dynamics-specific rule for font size strings

For Taiwanese in Han characters, local fonts should be used to display characters well. ClearType has been used from Vista. The corresponding ClearType font is Microsoft JhengHei. Italic style in English sentences should be replaced by normal style. Bold style is allowed unless there are UI display issues.

### 4.2.2 Localizing colloquialism, idioms, and metaphors

Rune's voice allows for the use of culture-centric colloquialisms, idioms and metaphors (collectively referred to "colloquialism").

Choose from the following options to express the intent of the source text appropriately.

- Do not attempt to replace the source colloquialism with a Taiwanese colloquialism (including 俗語 sio̍k-gí proverbs) that fits the same meaning of the particular context unless it is a perfect and natural fit for that context.
- Translate the intended meaning of the colloquialism in the source text (as opposed to literally translating the original colloquialism in the source text), but only if the colloquialism's meaning is an integral part of the text that can't be omitted.
- If the colloquialism can be omitted without affecting the meaning of the text, omit it.

**Samples of acceptable Taiwanese colloquialisms**

鬥陣 (tàu-tīn) (together; to team up)

鬥相共 (tàu-sann-kāng) (to help out; to lend a hand)

頂真 (tíng-tsin) (careful; meticulous)

好勢 (hó-sè) (all set; going smoothly)

內行的 (lāi-hâng--ê) (expert; someone who knows the trade)

巷仔內的 (hāng-á-lāi--ê) (insider; expert)

菜鳥仔 (tshài-tsiáu-á) (novice)

一兼二顧，摸蜊仔兼洗褲 (it kiam jī kòo, bong lâ-á kiam sé khòo) (to kill two birds with one stone; literally "doing two things at once: catching clams while washing your trousers")

食果子拜樹頭 (tsia̍h kué-tsí pài tshiū-thâu) (to be grateful to those who made something possible; literally "when you eat the fruit, honor the tree")

**Samples of unacceptable Taiwanese colloquialisms (provide English explanation for all the terms)**

These are mostly non-standard spellings chosen for their Mandarin sound (internet spellings). They are hard to read, and many readers find them mocking. Use the MOE form shown in parentheses.

伓 (毋 m̄) (not)

嘜 (莫 mài) (don't)

母湯 (毋通 m̄-thang) (must not; "no way")

安捏 (按呢 án-ne) (like this; so)

拍謝 (歹勢 pháinn-sè) (sorry; excuse me)

蝦米 (啥物 siánn-mih) (what)

賣 (袂 bē) (cannot; will not)

卡 (較 khah) (more; rather)

靠北, 夭壽 (vulgar or strong exclamations; never use them in product text)

### 4.2.3 Modifiers

In Taiwanese localized text, you often need to translate modifiers into different parts of speech, for example, modifiers can be translated as a verb, subjective complement, adverb, etc., for better readability.

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| Invalid value for the certificate validator type. | (-) 對憑證驗證程式類型無效的值。 | (+) 憑證驗證程式類型的值無效。 | In Taiwanese text, the meaning is "The value for the certificate validator type is invalid," which is more fluent translation. |
| Setup is optimizing your system for better performance. | (-) 安裝程式當咧最佳化系統，以得著較好的效能。 | (+) 為著提升效能，安裝程式當咧共系統最佳化。 | "better performance" is translated as a meaning of "to increase performance," which is more fluent translation. |
| For more effective troubleshooting, use this error message. | (-) 為著得著較有效的疑難排解，請使用這个錯誤訊息。 | (+) 若欲疑難排解較有效率，請用這个錯誤訊息。 | "more effective troubleshooting" is translated as a meaning of "to troubleshoot more effectively," which is more fluent translation. |

Also pay special attention when it comes to translating relative clauses. In Taiwanese, as in Chinese, the modified element always follows the modifier, no matter what kind of modifier it is and how long the modifier is. However, readers and listeners might get lost when the modifier is too long. Long pre-noun modifiers are even less natural in spoken Taiwanese than in written Mandarin.

With this in mind, avoid literal word-for-word translation or run-on sentences with stacked modifiers. The goal is to make the translated text sound natural.

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| The Chart Web Part is a Web Part that can be created and added to a SharePoint site to enable users to view performance and other types of information at a glance. | (-) 圖表網頁組件，會當建立並新增到 SharePoint 網站的網頁組件，予使用者對效能佮其他類型的資訊會當一目了然。 | (+) 你會當建立圖表網頁組件，閣共伊加入 SharePoint 網站，予使用者一目就看著效能佮其他類型的資訊。 | When translating strings that consist of relative clauses, do not simply use a comma to separate the modified and the modifier. |
| This document describes a number of the new features, and gives details about scenarios in which they may be useful. | (-) 這份文件會描述一寡新功能，閣詳細說明遮的功能可能真有路用的情境。 | (+) 這份文件會描述一寡新功能，閣詳細說明適合用遮的功能的情境。 | Avoid word-for-word translation. |

### 4.2.4 Nouns

In Taiwanese, no specific considerations are given to nouns since we do not have noun inflection and also do not distinguish singular/plural formation. Do not add the Mandarin plural suffix 們 to nouns; Taiwanese marks plural only in pronouns (阮, 咱, 恁, 𪜶). When plurality must be shown, use 遮的 (tsia-ê, these), 遐的 (hia-ê, those), 一寡 (tsi̍t-kuá, some) or 逐个 (ta̍k ê, each; every) before the noun. It is frequently omitted without affecting overall meaning and is also grammatically accepted.

### 4.2.5 Prepositions

Be aware of proper preposition use in translations. Many translators, influenced by the English language or by Mandarin, omit them, change the word order, or use Mandarin prepositions.

In Rune's voice, use of prepositions is another way to help convey a casual or conversational tone. Starting or ending a sentence with a preposition is acceptable practice in conveying this voice.

Pay attention to the correct use of the preposition in translations. Based on the context, the same preposition should be translated differently. For example, "for" is not always 「對」; "on" is not always 「頂懸」 (tíng-kuân). Use the Taiwanese prepositions 佇 (tī, at/in), 對 (tuì or uì, from), 共 (kā, to/for; marks the object), 佮 (kah, with) and 予 (hōo, to/for; by), not Mandarin 在, 從, 把, 跟, 給.

Example:

| US Expression | Taiwanese expression | Comment |
|---|---|---|
| Storage Expansion Card for Xbox Series X\|S | 適用 Xbox Series X\|S 的儲存擴充卡 | In this case, "for" is translated into 「適用」 |
| For external users, please contact your system administrator. | 若是外部使用者，請佮恁的系統管理員聯絡。 | In this case, "for" is translated into 「若是」 |
| Download the file from the website. | 對網站下載檔案。 | "from" is 對 (tuì or uì), not 從. |

### 4.2.6 Pronouns

In general, you do not have to translate every pronoun into Taiwanese. As long as the meaning is not affected, omit the pronouns for fluent flow of the text.

Taiwanese distinguishes two forms of "we." Use 咱 (lán) when "we" includes the user ("Let's get started" → 咱來開始). Use 阮 (guán) when "we" means the company or product and excludes the user ("We'll activate Windows for you" → 阮會替你啟用 Windows).

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| Add a page to My Content on your My Site. | (-) 佇你的「我的網站」新增網頁到「我的內容」。 | (+) 佇「我的網站」新增網頁到「我的內容」。 | Omit "your" for fluency. |
| This document describes a number of the new features, and gives details about scenarios in which they may be useful. | (-) 這份文件會描述一寡新功能，閣詳細說明伊可能真有路用的情境。 | (+) 這份文件會描述一寡新功能，閣詳細說明適合用遮的功能的情境。 | - Don't use the Mandarin non-human pronoun 它. Avoid 伊 for things when it is unclear. If necessary, repeat the noun with 這个 (tsit ê) or 遮的 (tsia-ê), as in the correction. Don't use the literary 其.<br>- For clarity, sometimes you may want to repeat the exact noun in place of the pronoun. |

### 4.2.7 Punctuation

In Taiwanese written in Han characters (including Hàn-lô), there are two sets of conventions for localization of Software and Documentation, the same as for Chinese (Traditional).

Please refer to the following tables and use the correct set of punctuations.

For Software, the convention is as follows:

| Half-width | Full-width |
|---|---|
| : | ， |
| ; | 。 |
| ! | 、 |
| ? | 《》 |
| () | ＜＞ |
| [] | 「」 |

For Documentation, the convention is as follows:

| Half-width | Full-width |
|---|---|
| () | ， |
| [] | 。 |
| | 、 |
| | 《》 |
| | ＜＞ |
| | 「」 |
| | ： |
| | ； |
| | ！ |
| | ？ |

For Tâi-lô (nan-Latn-TW-tailo), use half-width punctuation only, in both software and documentation, as the MOE romanization manual specifies: , . : ; ! ? ( ) [ ] " ". Follow each mark with one space, as in English. Do not use 、 or 《》 in fully romanized text.

The hyphen (-) and the double hyphen (--) in Tâi-lô are part of the spelling, not punctuation. Never replace them with dashes, never put spaces around them, and do not let automatic hyphenation break a Tâi-lô word anywhere except at an existing hyphen.

Detailed usage for some of these punctuations can be found in the following sections.

**Comma**

The full-width comma (，) is used in both software and document localization for Han text. Note a comma is used when enumerating several items in English while the enumeration comma (、) is used in Taiwanese written in Han characters.

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| This dialog box enables you to add constant input parameters, update input parameters, change the order of input parameters, and delete incorrect input parameters. | 你會當用這个對話方塊新增常數輸入參數、更新輸入參數、改變輸入參數的順序，佮刪除毋著的輸入參數。 | Please note the pattern for this kind of sentence is 、...、...，佮 (kah) |
| Content must be of type "empty", "eltOnly", "textOnly" or "mixed". | 內容必須是 "empty", "eltOnly", "textOnly" 抑是 "mixed" 型別。 | English commas are kept if most of the elements in a string are not localizable. For partially localized sentences, English punctuation should be used when the previous term and the coming term are unlocalized/English. Only punctuation next to Taiwanese terms/wording should be full-width. In addition, in partially localized sentences, the full-width period (。) should be used. |

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| Microsoft, Windows, Outlook, PowerPoint, Azure, and Xbox Game Pass are either registered trademarks or trademarks of Microsoft Corporation in the United States and/or other countries. | Microsoft, Windows, Outlook, PowerPoint, Azure 佮 Xbox Game Pass 是 Microsoft Corporation 佇美國及/或其他國家/地區的註冊商標抑是商標。 | This example shows comma handling only. Don't translate legal notices yourself: use the approved wording from the Language Portal, and if no approved Taiwanese wording exists, use the approved Chinese (Traditional) wording (see 5.2). |

**Colon**

Use the English colon (:) when translating UI. The full-width colon (：) is used in documentation, Help and web pages written in Han characters. Tâi-lô uses the English colon everywhere.

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| Invalid argument: %1 | 無效的引數: %1 | Software localization. |
| To activate the product, please follow these steps: | 若欲啟用產品，請照下面的步驟： | Document localization. |

**Dashes and hyphens**

Three different dash characters are used in English:

**(1) Hyphen**

The hyphen is used to divide words between syllables, to link parts of a compound word, and to connect the parts of an inverted or imperative verb form. In Tâi-lô, the hyphen joins the syllables of a word and the double hyphen marks the neutral tone (see 4.1).

**(2) En Dash**

The en dash ( – ) is used as a minus sign, usually with spaces before and after. In Taiwanese, keep it the same as English.

The en dash is also used in number ranges, such as those specifying page numbers. No spaces are used around the en dash in this case. In Taiwanese, please proceed as follows:

Example:

| English Text | Taiwanese text | Comment |
|---|---|---|
| 500–1000 | 500–1000 | When the strings contain only numbers, keep it as is. Mostly seen in software localization. |
| Persistence performance has increased by a factor of 2.5 – 3.0. | 持續性效能已經提升 2.5 到 3.0 倍。 | Depending on the context, you may want to use 到 (kàu) in place of the en dash for better flow of the text. |

**(3) Em Dash**

The em dash (—) is used to emphasize an isolated element or introduce an element that is not essential to the meaning conveyed by the sentence. In Taiwanese, it should not be used as it looks the same as the Han character for "one" (一). Oftentimes, there is no need for such punctuation through rephrasing. If punctuation is needed, you may want to use ( ), ： or en dash to emphasize the element. In Tâi-lô, rephrase as well; a dash next to hyphenated words is confusing.

**Ellipses (Suspension points)**

English (...) is used in both software and document localization.

Keep in mind the following when using ellipses/suspension points:

- If a UI containing ellipses appears in a descriptive string or procedural steps, you could omit ellipses.

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| Click "About..." for more information. | 若欲知影詳細，請揤一下 [關於]。 | "About..." is a UI. When it is enclosed in [ ], ellipses should be omitted. |

**Period**

The full-width period (。) is used in both software and document localization for Han text. Tâi-lô uses the English period (.).

Adhere to the following guidelines when determining whether to include a period at the end of a list or table entry:

- When a full sentence is followed by text enclosed in parentheses, remove the period before the opening parenthesis.

Example:

| English Text | Taiwanese Text | Comment |
|---|---|---|
| Wizard mode. (Default if no other parameters are specified.) | 精靈模式 (無指定其他參數的時是預設值)。 | Please pay attention to the position of the period. |

If your translation is longer than the English text, or if you split your translation into several independent sentences, use common sense and insert a period if it improves readability.

**Quotation marks**

In US source strings, you may find software references surrounded by English quotation marks.

English quotation marks are used when referring to UI entries, properties, reserved words, parameters, titles of manuals, chapters and sections, quoted passage, etc.

In Taiwanese, follow the rules as follows:

- **UI:** In US source strings, you may find software references surrounded by English quotation marks. In Taiwanese, UI should be enclosed with [ ]

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| Click "About" for more information. | 若欲知影詳細，請揤一下 [關於]。 | Brackets are used instead of quotation marks when referring to UI terms in software strings. |

- **Properties, reserved words, parameters:** Keep the quotation marks as English. No need to enclose these items with [ ]

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| Content must be of type "empty", "eltOnly", "textOnly" or "mixed". | 內容必須是 "empty", "eltOnly", "textOnly" 抑是 "mixed" 型別。 | Some of these items look the same as the localizable ones. When in doubt, consult English Online Help for the product. |

- **Titles of user guides, chapters and sections:** Use 《》 for books, manuals, etc. Use ＜＞ for chapters and sections. In Tâi-lô, use English double quotation marks for all titles.

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| ... see Chapter 12 in the Microsoft Word for Windows User's Guide. | ...請看《Microsoft Word for Windows 使用者指南》第十二章。 | 《》 for books, guides... |
| ... see "Special Characters" in chapter 4, "Programming Fundamentals." | …請看第四章＜程式寫作基礎＞內底的＜特殊字元＞這節。 | ＜＞ for chapters and sections... |

- **Quoted passage, new terms and emphasis:** Use 「」 for these scenarios in Han text, and English double quotation marks in Tâi-lô.

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| ... look on the World Wide Web. The World Wide Web is... | ...去「全球資訊網」看。全球資訊網是... | Used for new terms or words that are capitalized to catch readers' attention. |

**Parentheses**

English parentheses ( ) are used in both software and document localization.

There is no space between the parentheses and the text inside them.

When you add a Tâi-lô reading aid after a Han word, put it in parentheses after the word, following the spacing rules in 4.2.10: 揤 (tshi̍h). Use reading aids only in learning content or where a reading is genuinely ambiguous, not in regular UI.

### 4.2.8 Sentence fragments

In Rune's voice, use of sentence fragments helps convey a conversational tone. They are used whenever possible as they are short and to the point.

For Taiwanese, sentence fragments can also be used to convey a friendly and conversational tone, making translation short and straight to the point.

| English source text | Taiwanese long form | Taiwanese sentence fragment |
|---|---|---|
| Use the following steps. | 請照下面的步驟… | 請看下面… |
| Please refer to the diagram | 請參考下面這張圖 | 請看圖 |

### 4.2.9 Singular and plural

If a generic English word is to be kept untranslated, please remove the plural "s" and capitalize the first letter of the word.

Example:

| English text | Taiwanese text | Comment |
|---|---|---|
| Select one or more cookies | 選取一个抑是濟个 Cookie | Remove the plural "s" and capitalize the first letter of the word. |

**Numbers and measure words**

- Use Arabic numerals for counts, quantities, dates and times in UI and documentation. Use Han numerals only in fixed expressions (一擺 tsi̍t-pái, once; 一寡 tsi̍t-kuá, some) and in chapter numbers (第十二章).
- A number before a noun needs a Taiwanese measure word: 个 (ê, general), 位 (uī, people, polite), 台 (tâi, machines and devices), 本 (pún, books), 張 (tiunn, pictures and sheets), 項 (hāng, items), 擺 (pái, times). Don't use the Mandarin 個 or 部.
- Use the decimal point "." and the thousands separator "," (1,234.5). Write currency as NT$ 1,200 in UI; in running text 1,200 箍 (khoo) is acceptable.
- In Tâi-lô, write numbers as Arabic numerals, separated from words by a space: 3 ê tóng-àn. Spell numbers out only in learning content, following the MOE manual (tsa̍p-it, jī-tsa̍p-sann).

### 4.2.10 Spacing

Spacing is an important consideration when localizing the strings into Taiwanese.

The following general rules are applied:

- Half-width space needed between Han characters and English letters, Tâi-lô words or numbers

Example:

| English | Translated text | Comment |
|---|---|---|
| Serializers could not deal with unknown xsi:type information. | Incorrect: 序列化程式無法度處理毋知影的xsi:type 資訊。<br>Correct: 序列化程式無法度處理毋知影的 xsi:type 資訊。 | Space needed between Han characters and English letters |
| March 14, 2021 | 2021 年 3 月 14 日<br>Tâi-lô: 2021 nî 3 gue̍h 14 ji̍t | Space needed between Han characters and Arabic digits |
| Where do you want to put the file? | 欲共檔案 khǹg 佇佗位? | Hàn-lô: space needed on both sides of a Tâi-lô word. (Use the MOE character 囥 when the font supports it; this example shows the layout only.) |

- Half-width space needed between Han characters and half-width punctuation: ( ), [ ]

Example:

| English | Translated text |
|---|---|
| If you are using a third party (non-Windows) firewall, or a Windows Firewall that is subject to domain policy, you must manually configure the firewall for the caching features to work properly. | Incorrect: 若用協力廠商(非Windows) 防火牆，抑是受網域原則約束的 Windows 防火牆，你愛手動設定防火牆，快取功能才會當正常運作。<br>Correct: 若用協力廠商 (非 Windows) 防火牆，抑是受網域原則約束的 Windows 防火牆，你愛手動設定防火牆，快取功能才會當正常運作。 |
| Right-click the RFID process. | Incorrect: 用滑鼠正爿揤一下[RFID 處理程序]。<br>Correct: 用滑鼠正爿揤一下 [RFID 處理程序]。 |

However, the above rule does not apply to : ; ! ?

Example:

| English | Translated text | Comment |
|---|---|---|
| Search: | 揣: | n\a |
| Remote ADO Error: Either BOF or EOF is True, or the current record has been deleted; the operation you requested requires a current record. | 遠端 ADO 錯誤: BOF 抑是 EOF 是 True，抑是目前的記錄已經刪除矣; 你要求的操作需要有目前的記錄。 | In this case, no space before : and ; the space after them are kept as is. |

- No space needed around full-width punctuation marks

Example:

| English | Translated text | Comment |
|---|---|---|
| To identify yourself, please enter your extension or full phone number followed by pound (#). | 若欲表明你的身分，請輸入分機號碼抑是完整的電話號碼，上尾才揤井字鍵 (#)。 | No space needed between Han characters and full-width punctuation. |
| The BTSLIBinterop.jar file is generated by the EnterpriseOne system by following the instructions included in the Installation Guide for the adapters. | BTSLIBinterop.jar 檔案是照配接器《安裝指南》內底的指示，由 EnterpriseOne 系統產生。 | No space needed between Han characters and full-width punctuation. |

- Tâi-lô: separate words with one space and join syllables of one word with hyphens, as described in 4.1. Do not add spaces inside a hyphenated word.

### 4.2.11 Syntax

Syntax and register differ between Taiwanese and English, and also between Taiwanese and Mandarin, in the following ways:

**Difference #1** Passive voice is used very frequently in English sentences. In Taiwanese, passive voice is avoided. Mandarin 被 is not used in Taiwanese at all; the Taiwanese passive uses 予 (hōo) and normally needs an agent (予人刣掉, hōo lâng thâi-tiāu). If the translated text contains many passive sentences, it does not sound natural and compromises the overall readability. Please rephrase the source in the active voice.

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| The Chart Web Part is a Web Part that can be created and added to a SharePoint site to enable users to view performance and other types of information at a glance. | (-) 圖表網頁組件會當被建立並新增到 SharePoint 網站的網頁組件，予使用者對效能佮其他類型的資訊會當一目了然。 | (+) 你會當建立圖表網頁組件，閣共伊加入 SharePoint 網站，予使用者一目就看著效能佮其他類型的資訊。 | Rephrase in the active voice. |
| The file is saved automatically. | (-) 會自動儲存檔案。 | (+) 系統會自動儲存檔案。 | Avoid using the 會...。 pattern with 會 beginning a sentence. Though constructed in the active voice, the original translation is vague because the underlying subject that performs the "save" action is missing. |
| A work item, also called a task, is an activity that is assigned to and must be executed by an actor. | (-) 工作項目，嘛被稱做工作，是一个被指派予執行者的活動，而且必須被執行者執行。 | (+) 工作項目嘛叫做工作，是指派予執行者的活動，而且必須由執行者執行。 | |
| The file is saved automatically. | (-) 檔案會自動被儲存。 | (+) 檔案會自動儲存。 | |

**Difference #2** Taiwanese asks yes/no questions with 敢 (kám) before the verb, or with a question tag at the end (…無？ …bô?, …毋？ …m̄?). Don't use the Mandarin question particle 嗎.

| English | Less fluent translation | Correction |
|---|---|---|
| Do you want to save changes? | (-) 你要儲存變更嗎? | (+) 你敢欲儲存變更? |
| Is this your account? | (-) 這是你的帳號嗎? | (+) 這敢是你的帳號? |

**Difference #3** When an instruction acts on an object (close it, delete the file), Taiwanese often puts the object before the verb with 共 (kā). Use this structure instead of Mandarin 把.

| English | Less fluent translation | Correction |
|---|---|---|
| Turn off Bluetooth. | (-) 請把藍牙關掉。 | (+) 請共藍牙關掉。 |

### 4.2.12 Verbs

In Rune's US English source voice, verb tense helps to convey clarity. Simple tenses are used. The easiest tense to understand is the simple present, like we use in this guide. Avoid future tense unless you are describing something that will really happen in the future and the simple present tense is inapplicable. Use simple past tense when you describe events that have already happened.

Taiwanese verbs do not inflect. Show completed actions with 矣 (--ah, neutral tone) at the end of the clause (已經儲存矣), future or intended actions with 會 (ē) or 欲 (beh), and the negative of past actions with 無 (bô) (無儲存), not Mandarin 沒有.

Continuous operations are usually expressed in English with a gerund, which should be translated into Taiwanese with the pattern 當咧... (tng-teh) or 咧... (teh). Don't use Mandarin 正在....

Example:

| English | Preferred translation | Please avoid... | Comment |
|---|---|---|---|
| Saving text file… | (+) 當咧儲存文字檔… | (-) 儲存文字檔中…<br>(-) 正在儲存文字檔… | Though 中 could be used, it is less fluent and might cause confusion in some cases. 正在 is Mandarin. |
| Completing installation… | (+) 當咧完成安裝… | (-) 完成安裝中… | |

In English, the titles for chapters usually begin with phrases such as "Working with …" or "Using …" Do not apply the pattern 當咧... as these titles have nothing to do with continuous operations.

Example:

| English | Correct translation | Incorrect translation |
|---|---|---|
| Using Paint | (+) 使用小畫家 | (-) 當咧使用小畫家 |
| Selecting and editing objects | (+) 選取佮編輯物件 | (-) 當咧選取佮編輯物件 |

# 5 Localization considerations

Localization means that the translated text needs to be adapted to the local language, customs and standards.

The language in Rune should have the "look and feel" of software originally written in Taiwanese, using idiomatic syntax and terminology, while at the same time maintaining a high level of terminological consistency, so as to guarantee the maximum user experience and usability for our customers.

## 5.1 Accessibility

Accessibility options and programs are designed to make the computer usable by people with cognitive, hearing, physical, or visual disabilities.

Hardware and software components engage a flexible, customizable user interface, alternative input and output methods, and greater exposure of screen elements. Some accessible products and services may not be available in Taiwanese. Double-check with the appropriate resources.

In particular, screen readers and text-to-speech voices usually have no Taiwanese voice and read Han characters with Mandarin pronunciation. Han-character Taiwanese read in Mandarin is often unintelligible (毋著, 佇, 揣 have no meaningful Mandarin reading in context). For accessibility-critical content, check whether the product offers a Taiwanese voice or a Tâi-lô edition, and flag strings that a Mandarin voice would misread.

General accessibility information can be found at https://www.microsoft.com/en-us/accessibility/.

## 5.2 Applications, products, and features

Application/product names are often trademarked or may be trademarked in the future and are therefore rarely translated. Occasionally, feature names are trademarked, too (e.g. IntelliSense™).

Sometimes product names can be confused with general component names. For example, "Microsoft Transaction Server," "Microsoft Message Queue" and "Microsoft Distributed Transaction Coordinator" are product names so they should be left in English. During the localization process, you may encounter "transaction server (異動伺服器)," "message queue (訊息佇列)," which are not specific product names but just general component names so they should be translated. You can distinguish them by whether "Microsoft" precedes them or not, or sometimes based on the context.

Product names are also often confused with applets or built-in component names. For example, "Microsoft Notepad (Microsoft 記事本)" is not a separate product but one of the built-in components in Windows. So it can be localized. Use the same localized name as the zh-TW product unless the Language Portal gives a Taiwanese name, so that users can find the feature in either language.

There are some cases where product names are translated in unavoidable circumstances. Such examples are packages, marketing materials and press releases.

**Version numbers**

Version numbers always contain a period (e.g. Version 4.2). Note the following punctuation examples of "Version x.x":

| US English | Taiwanese target |
|---|---|
| Version 4.2 | 4.2 版 (pán)<br>Tâi-lô: Pán-pún 4.2 |

Version numbers are usually also a part of version strings, but technically they are not the same.

**Translation of version strings**

Product, feature and component names are often located in the so-called "version strings" as they appear in the software.

Version strings that contain copyright information should always be translated.

Example:

| US English | Taiwanese target |
|---|---|
| © 2022 Microsoft Corporation. All rights reserved. | Refer to the Language Portal to check the correct translations of "All rights reserved" and "Microsoft Corporation." If no approved Taiwanese legal wording exists, use the approved Chinese (Traditional) wording; do not create your own legal text. |

## 5.3 Trademarks

Trademarked names (including Rune and third-party trademarks such as Microsoft) shouldn't be localized unless local laws require translation and an approved translated form of the trademark is available. A list of Microsoft trademarks is available for your reference at the following location: https://www.microsoft.com/en-us/legal/intellectualproperty/Trademarks/

Do not transliterate trademarks into Tâi-lô in the romanized locale; keep them in their original spelling.

## 5.4 Localization rules for special URLs

- If the URL is embedded in the text and the destination page is already localized, then the translation must be consistent with that on the actual page.
- If the URL is embedded in the text and the destination page is not localized yet, please translate the link text and add (英文) at the end of the text so the users know they are going to be directed to an unlocalized website. In Tâi-lô, add (Ing-bûn).
- If the URL is embedded in the text and the destination page is available in Mandarin (zh-TW) but not in Taiwanese, translate the link text and add (華語) at the end of the text. In Tâi-lô, add (Huâ-gí).

**Note:** (英文) and (華語) do not refer to the original English text. These characters must be added as is to let the users know which language the destination page is in.

- If the URL is not embedded in the text but explicitly mentions the download location or URL destination: the translation must be consistent with that on the actual page if the page is already localized.
- If the URL is not embedded in the text but explicitly mentions the download location or URL destination: please translate the link text and add (英文) or (華語) at the end of the text if the page is not localized into Taiwanese yet, so the users know they are going to be directed to a page in another language.

Example:

Source: The Windows reference document titled "User Guide," which is available for download at http://www.microsoft.com
Translation: Windows 參考文件＜使用者指南＞(英文) 會當對 http://www.microsoft.com 下載。

- If the URL leads to an article that is machine-translated: instead of using the machine-translated title, please translate the link text on your own and add (機器翻譯) at the end of the text, so the users know they are going to be directed to a machine-translated page. In Tâi-lô, add (Ki-khì huan-i̍k).

## 5.5 Reference materials without translations

During translation, you might come across some reference book titles in the appendix, here are some guidelines for you to follow.

**Localization rules for special reference materials**

- For books that are not translated into Taiwanese or Chinese, please keep the title in English. If a book has a published Chinese (Traditional) translation, use that published title.

  Source: This article contains comments, corrections, and information in "Introducing Software Localization in Microsoft".
  Translation: 佇 "Introducing Software Localization in Microsoft" 這本冊內底，這篇文章包含相關的註解、修正佮資訊。

- For chapters and sections that are not translated in the book, please keep them in English.

  Source: For information, view the "Industry Today" in "Introducing Software Localization in Microsoft".
  Translation: 若欲知影詳細，請看 "Introducing Software Localization in Microsoft" 內底的 "Industry Today" 這節。

- If a passage is excerpted from a book that is not translated, please keep the original text and add your own translation in parentheses.

  Source: Terminology management is the key to the success of the project. We need to start to collect the terminologies as early as possible in order to keep the content consistent.
  Translation: Terminology management is the key to the success of the project. We need to start to collect the terminologies as early as possible in order to keep the content consistent. (詞彙管理是專案成功的關鍵。咱愛較早開始收集詞彙，內容才會一致。)

## 5.6 Software considerations

This section refers to all menus, menu items, commands, buttons, check boxes, etc., which should be consistently translated in the localized product.

### 5.6.1 Arrow keys

The arrow keys move input focus among the controls within a group. Pressing the right arrow key moves input focus to the next control in tab order, whereas pressing the left arrow moves input focus to the previous control. Home, End, Up, and Down also have their expected behavior within a group. Users can't navigate out of a control group using arrow keys.

### 5.6.2 Error messages

Error messages are messages sent by the system or a program, informing the user of an error that must be corrected in order for the program to keep running. The messages can prompt the user to take action or inform the user of an error that requires rebooting the computer.

Considering the underlying principles of Rune's voice, translators are encouraged to apply them to ensure target translation is more natural, empathetic and not robot-like.

In the US product you can often find messages that are phrased differently even though they have the same meaning. Try to avoid this in the localized Taiwanese version. Use one standard translation as in the examples below:

| English term | Correct Taiwanese translation |
|---|---|
| Press F1 to get Help<br>If you want Help press F1<br>To get Help press F1 | 揤 F1 看說明 |
| Not enough memory<br>Insufficient memory<br>There is not enough memory | 記憶體無夠 |
| Save changes to %1?<br>Do you want to save changes to %1? | 敢欲儲存對 %1 的變更? |

**Taiwanese style in error messages**

It is important to use consistent terminology and language style in the localized error messages, and not just translate them as they appear in the US product.

**Standard phrases in error messages**

When translating standard phrases, standardize. Note that sometimes the US uses different forms to express the same thing.

The phrases below commonly occur in error messages. When you are translating them, try to use the provided target phrases. However, feel free to use other ways to express the source meaning if they work better in the context.

Examples:

| English | Translation | Example | Comment |
|---|---|---|---|
| Cannot …<br>Could not … | 無法度... (bô-huat-tōo) | Source: Cannot delete the file.<br>Target: 無法度刪除檔案。 | 袂當... (bē-tàng) is also correct; choose one per product and use it consistently. Don't use Mandarin 無法. |
| Failed to …<br>Failure of … | 無法度... | Source: Failed to delete the file.<br>Target: 無法度刪除檔案。 | Recommended translation. |
| Cannot find …<br>Could not find …<br>Unable to find …<br>Unable to locate … | 揣無... (tshuē-bô) | Source: Unable to locate data source.<br>Target: 揣無資料來源。 | n/a |
| Not enough memory<br>Insufficient memory<br>There is not enough memory<br>There is not enough memory available | 記憶體無夠 | Source: There is not enough memory available to perform the operation.<br>Target: 記憶體無夠，無法度執行這項作業。 | If another phrase is attached to this type of string, use "無法度+Verb" |
| ... is not available<br>... is unavailable | 無法度使用... / ...袂當用 | Source: Internet access is not available.<br>Target: 無法度使用網路。 | If the subject is a person, then this might be 無佇線頂, 無閒 (bô-îng) or 揣無人, depending on the context. |
| You might want to...<br>You may want to.... | 建議你... | Source: You might want to use the latest version.<br>Target: 建議你用上新的版本。 | Please avoid 你可能想欲... |

**Error messages containing placeholders**

When localizing error messages containing placeholders, try to find out what will replace the placeholder. This is necessary for the sentence to be grammatically correct when the placeholder is replaced with a word or phrase. Note that the letters used in placeholders convey a specific meaning, see examples below:

%d, %ld, %u, and %lu means <number>
%c means <letter>
%s means <string>

Examples of error messages containing placeholders:

"Checking Web %1!d! of %2!d!" means "Checking Web <number> of <number>."
"INI file "%1!-.200s!" section" means "INI file "<string>" section."

In Taiwanese, note that:

1. A measure word, such as 位, 台, 本, 个, is needed if the placeholder means <number>. See 4.2.9.

For example:

| Source | Translation | Notes |
|---|---|---|
| %d users are online. | %d 位使用者佇線頂。 | Add appropriate measure words according to the nouns. |

2. No space is needed if the placeholder is to be replaced with a localized string.

For example:

| Source | Translation | Notes |
|---|---|---|
| Click the Finish button to exit the [Wizard]. | 揤一下 [\\[]完成[\\]] 鈕仔來結束[Wizard]。 | [Wizard] will be replaced with a localized name. Therefore, there is no need to keep a space between 結束 and [Wizard]. |

3. In the Tâi-lô locale, a placeholder replaced by a number is followed by a space and the measure word: %d uī sú-iōng-tsiá.

### 5.6.3 Keyboard shortcuts

Sometimes, there are underlined or highlighted letters in menu options, commands or dialog boxes. These letters refer to keyboard shortcuts, which help the user to perform tasks more quickly. For example, the following menu options:

<u>N</u>ew
<u>C</u>ancel
<u>O</u>ptions

| Keyboard shortcuts special options | Usage: Is it allowed? | Notes |
|---|---|---|
| "Slim characters," such as I, l, t, r, f can be used as keyboard shortcuts | yes | Always convert the lowercase letter to the uppercase one.<br>Example:<br>Source: Exi&t<br>Target: 離開(&T) |
| Characters with downstrokes, such as g, j, y, p and q can be used as keyboard shortcuts | yes | Always convert the lowercase letter to the uppercase one.<br>Example:<br>Source: Re&play<br>Target: 重播(&P) |
| Extended characters can be used as keyboard shortcuts | n/a | Never use a Han character or an accented Tâi-lô letter (á, a̍) as an access key. |
| An additional letter, appearing between brackets after item name, can be used as keyboard shortcuts | yes | n/a |
| A number, appearing between brackets after item name, can be used as keyboard shortcut | yes | n/a |
| A punctuation sign, appearing between brackets after item name, can be used as keyboard shortcut | yes | n/a |
| Duplicate keyboard shortcuts are allowed when no other character is available | no | n/a |
| No keyboard shortcut is assigned when no more characters are available (minor options only) | n/a | n/a |

Content writers usually just refer to "keyboard shortcuts" in content for a general audience. In localization, however, we distinguish the following terms:

| Term | Usage |
|---|---|
| access key | A subtype of keyboard shortcut. A letter or number that the user types to access UI controls that have text labels. Access keys are assigned to top-level controls so that the user can use the keyboard to move through the UI quickly.<br>Example: F in Alt+F<br>Example in UI localization: H&ome<br>In keyboard shortcuts, most access keys are used with the Alt key. |
| key tip | The letter or number that appears in the ribbon when the Alt key is pressed.<br>In UI localization, the key tip is the last character present in the strings after the "`" character.<br>Example: In UI localization Home`H |
| shortcut key | A subtype of keyboard shortcut. A key that the user types to perform a common action without having to go through the UI. Shortcut keys are not available for every command.<br>Example: Ctrl+N, Ctrl+V<br>In keyboard shortcuts, most shortcut keys are used with the Ctrl key.<br>Ctrl+letter combinations and function keys (F1 through F12) are usually the best choices for shortcut keys. |

For Taiwanese in Han characters, the convention of translating strings with keyboard shortcuts is

"translated text(KeyboardShortcut symbolCapitalized latin key character)"

No space is needed between the translated text and ( )

For the Tâi-lô locale, use the same convention, so that the access key does not depend on a letter with a tone mark: Lī-khui(&T). If the access key letter is an unaccented letter of the first syllable, you may place the ampersand in the word instead (&Lī-khui).

Examples:

| Source | Correct example | Incorrect example |
|---|---|---|
| &Exit | 離開(&E) | 離開(E) |
| Pr&int | 列印(&I) | 列印(&i) |
| Re&play | 重播(&P) | 重播 (&P) |
| Capture object &1 | 擷取物件 1(&1) | 擷取物件一(&1) |
| &MIME | MIME(&M) | MIME |
| &amp;About | 關於(&amp;A) | 關於(&A) |
| Show _More Buttons | 顯示閣較濟鈕仔(_M) | 顯示閣較濟鈕仔(&M) |
| Home`H | 常用`H | 常用(&H) |
| Co&ndition`O | 條件(&N)`O | 條件(&N)O |
| &Preview in Multiple Browsers (800 x 600) | 用濟種瀏覽器預覽 (800 x 600)(&P) | 用濟種瀏覽器預覽(&P)(800 x 600) |

However, there are some other scenarios to be noticed:

1. If a string is followed by "!" or "?", put the keyboard shortcut behind them.

Examples:

| Source | Correct example | Incorrect example |
|---|---|---|
| &Start! | 開始!(&S) | 開始(&S)! |
| &Stop? | 停止?(&S) | 停止(&S)? |

2. If a string is followed by ":", ">" or "...", put the keyboard shortcut before them.

Examples:

| Source | Correct example | Incorrect example |
|---|---|---|
| &Search: | 揣(&S): | 揣:(&S) |
| Ne&xt > | 下一步(&X)> | 下一步>(&X) |
| A&bout... | 關於(&B)... | 關於...(&B) |
| Hyperl&ink...`H | 超連結(&I)...`H | 超連結(&I)`H... |

3. If a full sentence ends with a period, put the keyboard shortcut after the period.

But if a sentence is long, it is also acceptable to delete the period and add the keyboard shortcut directly.

For example, 長句。(&W) or 長句(&W)

4. On rare occasions, a source string could only consist of numbers, a single letter or a punctuation mark. In this case, please keep it as is.

Examples:

| Source | Correct example | Incorrect example |
|---|---|---|
| 1 | 1 | 1(&1) |
| 100% | 100% | 100% (&1) |
| 800 x 600 | 800 x 600 | 800 x 600 (&8) |
| S | S | S(&S) |
| ... | ... | …(&.) |

### 5.6.4 Keys

In English, references to key names, like arrow keys, function keys and numeric keys, appear in normal text (not in small caps).

**Key names**

Keys printed with English names on Taiwanese keyboards keep their English names. Keys described by function use 鍵 (kiān).

| English key name | Taiwanese key name |
|---|---|
| Alt | Alt |
| Backspace | 倒退鍵 (tò-thè-kiān) |
| Break | Break |
| Caps Lock | Caps Lock |
| Ctrl | Ctrl |
| Delete | Delete |
| Down Arrow | 向下鍵 |
| End | End |
| Enter | Enter |
| Esc | Esc |
| Home | Home |
| Insert | Insert |
| Left Arrow | 向左鍵 |
| Num Lock | Num Lock |
| Page Down | Page Down |
| Page Up | Page Up |
| Pause | Pause |
| Right Arrow | 向右鍵 |
| Scroll Lock | Scroll Lock |
| Shift | Shift |
| Spacebar | 空白鍵 (khàng-pe̍h-kiān) |
| Tab | Tab |
| Up Arrow | 向上鍵 |
| Windows key | Windows 鍵 |
| print screen | PRTSC SYSRQ |
| menu key | 功能表鍵 |

Use 向上鍵, 向下鍵, 向左鍵 and 向右鍵 as key names. When running text describes a direction or position rather than a key, use the Taiwanese words 倒爿 (tò-pîng, left) and 正爿 (tsiànn-pîng, right).

### 5.6.5 Numeric keypad

It is recommended that you avoid distinguishing numeric keypad keys from the other keys, unless it is required by a given application. If it is not obvious which keys need to be pressed, provide necessary explanations.

### 5.6.6 Shortcut keys

Shortcut keys are keystrokes or combinations of keystrokes used to perform defined functions in a software application. Shortcut keys replace menu commands and are sometimes given next to the command they represent. While access keys can be used only when available on the screen, shortcut keys can be used even when they are not accessible on the screen.

The shortcut keys of the Taiwanese product are the same as those of the Chinese (Traditional) product it is built on. Do not change the key assignments when translating; only translate the command names.

**Standard shortcut keys**

| US command | US English shortcut key | Taiwanese command | Taiwanese shortcut key |
|---|---|---|---|
| **General Windows shortcut keys** | | | |
| Help window | F1 | 說明視窗 | F1 |
| Context-sensitive Help | Shift+F1 | 線頂即時說明 | Shift+F1 |
| Display pop-up menu | Shift+F10 | 顯示快顯功能表 | Shift+F10 |
| Cancel | Esc | 取消 | Esc |
| Activate\Deactivate menu bar mode | F10 | 啟用 / 停用功能表列模式 | F10 |
| Switch to the next primary application | Alt+Tab | 切換到下一个主要應用程式 | Alt+Tab |
| Display next window | Alt+Esc | 顯示下一个視窗 | Alt+Esc |
| Display pop-up menu for the window | Alt+Spacebar | 顯示這个視窗的快顯功能表 | Alt+空白鍵 |
| Display pop-up menu for the active child window | Alt+- | 顯示目前子視窗的快顯功能表 | Alt+- |
| Display property sheet for current selection | Alt+Enter | 顯示目前選項的屬性表 | Alt+Enter |
| Close active application window | Alt+F4 | 關掉使用中應用程式的視窗 | Alt+F4 |
| Switch to next window within (modeless-compliant) application | Alt+F6 | 切換到非強制回應應用程式內底的下一个視窗 | Alt+F6 |
| Capture active window image to the Clipboard | Alt+Prnt Scrn | 共使用中視窗的影像擷取到剪貼簿 | Alt+Prnt Scrn |
| Capture desktop image to the Clipboard | Prnt Scrn | 共桌面影像擷取到剪貼簿 | Prnt Scrn |
| Access Start button in taskbar | Ctrl+Esc | 存取 [開始] 鈕仔 | Ctrl+Esc |
| Display next child window | Ctrl+F6 | 顯示下一个子視窗 | Ctrl+F6 |
| Display next tabbed pane | Ctrl+Tab | 顯示下一个索引標籤窗格 | Ctrl+Tab |
| Launch Task Manager and system initialization | Ctrl+Shift+Esc | 啟動工作管理員佮系統初始化作業 | Ctrl+Shift+Esc |
| **File menu** | | | |
| File New | Ctrl+N | 檔案 > 開新檔案 | Ctrl+N |
| File Open | Ctrl+O | 檔案 > 拍開舊檔 | Ctrl+O |
| File Close | Ctrl+F4 | 檔案 > 關掉檔案 | Ctrl+F4 |
| File Save | Ctrl+S | 檔案 > 儲存檔案 | Ctrl+S |
| File Save as | F12 | 檔案 > 另外儲存新檔 | F12 |
| File Print Preview | Ctrl+F2 | 檔案 > 預覽列印 | Ctrl+F2 |
| File Print | Ctrl+P | 檔案 > 列印 | Ctrl+P |
| File Exit | Alt+F4 | 檔案 > 離開 | Alt+F4 |
| **Edit menu** | | | |
| Edit Undo | Ctrl+Z | 編輯 > 復原 | Ctrl+Z |
| Edit Repeat | Ctrl+Y | 編輯 > 重做 | Ctrl+Y |
| Edit Cut | Ctrl+X | 編輯 > 剪下 | Ctrl+X |
| Edit Copy | Ctrl+C | 編輯 > 複製 | Ctrl+C |
| Edit Paste | Ctrl+V | 編輯 > 貼上 | Ctrl+V |
| Edit Delete | Ctrl+Backspace | 編輯 > 刪除 | Ctrl+倒退鍵 |
| Edit Select All | Ctrl+A | 編輯 > 全選 | Ctrl+A |
| Edit Find | Ctrl+F | 編輯 > 揣 | Ctrl+F |
| Edit Replace | Ctrl+H | 編輯 > 取代 | Ctrl+H |
| Edit Go To | Ctrl+G | 編輯 > 去到 | Ctrl+G |
| **Help menu** | | | |
| Help | F1 | 說明 | F1 |
| **Font format** | | | |
| Italic | Ctrl+I | 斜體 | Ctrl+I |
| Bold | Ctrl+B | 粗體 | Ctrl+B |
| Underlined\Word underline | Ctrl+U | 底線 | Ctrl+U |
| Large caps | Ctrl+Shift+A | 大寫字 | Ctrl+Shift+A |
| Small caps | Ctrl+Shift+K | 小型大寫字 | Ctrl+Shift+K |
| **Paragraph format** | | | |
| Centered | Ctrl+E | 置中 | Ctrl+E |
| Left aligned | Ctrl+L | 倒爿對齊 (tò-pîng tuì-tsê) | Ctrl+L |
| Right aligned | Ctrl+R | 正爿對齊 (tsiànn-pîng tuì-tsê) | Ctrl+R |
| Justified | Ctrl+J | 兩爿對齊 | Ctrl+J |

### 5.6.7 Special scenarios

**Special scenarios**

1. When a UI appears in the string from an msi installer, use [\\[] for [ , and [\\]] for ].

Example:

| Source text | Taiwanese text | Notes |
|---|---|---|
| Please click OK to continue. | 請揤一下 [\\[]確定[\\]] 繼續。 | This is because in msi files, variables are enclosed in [ ]. Therefore, we need to escape the brackets. |

2. Property names do not need to be enclosed in [ ]

Example:

| Source text | Taiwanese text |
|---|---|
| The ProcessName property contains the name of the process. | ProcessName 屬性包含處理程序的名稱。 |

### 5.6.8 User interface

When localizing UI terms in software strings, enclose UI terms with square brackets ([ ]). As for UI terms in documentation and online help, move the UI out of the `<bold>`, `<italic>` or `<ui>` tags, and enclose it with square brackets ([ ]). In the Tâi-lô locale, use the same square brackets.

Example:

| Source text | Taiwanese text | Notes |
|---|---|---|
| In `<embeddedLabel>`RFID Manager`</embeddedLabel>`, under the `<ui>`Processes`</ui>` node, right-click the RFID process, and then click `<ui>`Stop`</ui>`. | 佇 [RFID 管理員]`<embeddedLabel></embeddedLabel>`的 [處理序]`<ui></ui>` 節點下跤，用滑鼠正爿揤一下 [RFID 處理程序]，才閣揤一下 [停止]`<ui></ui>`。 | See the position of the UI entries and the tags. |

**Notes:** When program names or the word "Control Panel" appear in English text, those terms should be enclosed with square brackets ([ ]) only when they are used as a command to run.

The following table lists the types of items that need to be enclosed and need not to be enclosed in [ ].

| Type | Need [ ]? | English text | Translated text |
|---|---|---|---|
| Check box | Y | Select the Match Case check box. | 選取 [大細寫愛相仝] 核取方塊。 |
| Combo box | Y | In the Font box, type or select the size you want to use. | 佇 [字型大小] 下拉式方塊，輸入抑是選取你欲用的大小。 |
| Command button | Y | Click OK. | 揤一下 [確定]。 |
| Menu | Y | The File menu | [檔案] 功能表 |
| Windows | Y | Untitled - Notepad window | [無標題 - 記事本] 視窗 |
| Folder | Y | My Favorites | [我的最愛] |
| Field | Y | the Form field | [表單] 欄位 |
| Button | Y | the Unfold button | [展開] 鈕仔 |
| Tab | Y | On the Tools menu, click Options, and then click the View tab. | 佇 [工具] 功能表，照順序揤一下 [選項] 佮 [檢視] 索引標籤。 |
| List box | Y | the Files of type list box | [檔案類型] 清單方塊 |
| Views | Y | Full Screen view | [全螢幕] 檢視 |
| Option button | Y | Select the Landscape option button. | 選取 [橫向] 選項鈕仔。 |
| Dialog box | Y | The Options dialog box | [選項] 對話方塊 |
| Icon | N | Click the Microsoft Edge icon. | 揤一下 Microsoft Edge 圖示 |
| View (not capitalized) | N | Switch to normal view. | 切換到標準模式 |
| Window (not capitalized) | N | ... in the document window ... | 佇文件視窗內底 |
| Program or group | N | ... Microsoft Edge shows the file structure. Click Microsoft Edge to open it. | ... Microsoft Edge 顯示出檔案結構。揤一下 Microsoft Edge 共伊拍開。 |
| File | N | Open the Letter to Joe file | 拍開檔案 Letter to Joe - 抑是 - 拍開「予阿喬的批」這个檔案 |
| Location | N | C:\folder1\file.ext | C:\folder1\file.ext |
| URL | N | Please link to http://www.microsoft.com/taiwan/ for the detailed information. | 若欲知影詳細，請連到 http://www.microsoft.com/taiwan/。 |

## 5.7 Voice video considerations

A good product or tutorial video addresses only one intent (one customer problem), is not too long, has high audio quality, has visuals that add to the information, and uses the right language variant/dialect/accent in voiceover.

For Taiwanese, use the general ("prevailing") accent that the MOE dictionary gives as the main reading of each word, and keep it consistent within a video. Do not switch to Mandarin readings for words written in Han characters; voice talent should read the script in Taiwanese throughout, except for product names and English terms (see 5.7.1).

**Successful techniques for voicing video content**

- **Focus on the intent.** Show the best way to achieve the most common task and stick to it.
- **Show empathy.** Understand and acknowledge the viewer's situation.
- **Use SEO (Search Engine Optimization).** Include search phrases in the title, description, and headers so that people can easily find the topic. Include both the Taiwanese and the Mandarin (華語) form of key search terms in the description, since many users search in Mandarin.
- **Talk to the customer as if they are next to you,** watching you explain the content.
- **Record a scratch audio file.** Check for length, pace and clarity.

### 5.7.1 English pronunciation

Generally speaking, English terms and product names left unlocalized in target material should be pronounced the English way. For instance, Microsoft must be pronounced the English way. However, when Taiwanese has an established pronunciation for some common term, the local pronunciation should be used (for example, 電腦 tiān-náu, 網路 bāng-lōo).

| Example | Phonetics | Comment |
|---|---|---|
| SecurID | [sɪˈkjʊər aɪ diː] | 照英文讀做 Secure ID |
| .NET | [dot net] | . reads as dot |
| Skype | [skaɪp] | Product names are always pronounced the way they are pronounced in the source language |
| Azure | [ˈæʒɚ] | Product names are always pronounced the way they are pronounced in the source language |

**Acronyms and abbreviations**

If acronyms are pronounced like real words, read them as common English words (For example, RADIUS should be pronounced as [ˈreɪdiəs]). Be careful only to use approved acronyms and abbreviations of terms. Do not use abbreviated forms of fictitious names that appear elsewhere in the documentation in their full form. Other abbreviations which cannot be read like real words, they should be pronounced letter by letter (For example: HTML should be pronounced as H,T,M,L).

**Numbers**

Read numbers in Taiwanese. Counts before a measure word use the colloquial readings (1 个 tsi̍t ê, 2 个 nn̄g ê). Digit strings, such as phone numbers, codes and version numbers, are read digit by digit, with 0 read as 空 (khòng). Read years as full numbers or digit by digit, but be consistent within a video.

**URLs**

"http://" should be left out; the rest of the URL should be read entirely.

"www" should be pronounced as "triple w" or "w,w,w."

The "dot" can be pronounced the Taiwanese way "點" (tiám).

| Example | Phonetics | Comment |
|---|---|---|
| http://www.microsoft.com/tw | w,w,w 點 Microsoft 點 com 斜線 (siâ-suànn) tw | 英文詞彙請直接照英文讀 |

**Punctuation marks**

Most punctuation marks are naturally implied by the sound of voice, e.g. ? ! : ; ,

En Dash (–) is used to emphasize an isolated element. It should be pronounced as a comma, i.e. as a short pause.

**Special characters**

Pronounce special characters such as / \ ˘ < > + - using the Taiwanese translations approved in the Language Portal. Where none exists, use the plain Taiwanese name (for example, + 加號, / 斜線).

### 5.7.2 Tone

Use a tone matching the target audience, e.g. a more informal, playful and inspiring tone may be used for Rune and similar consumer apps, or formal, informative, and factual in technical texts etc.

The tone to be used when localizing in Taiwanese should be semi-formal and friendly. When translating software strings and help resources, never talk down to the users; instead, use a friendly tone. Imagine you are helping a friend or a family member to get started with the product. The goal is to make users feel comfortable using Rune. Avoid both extremes: bookish literary readings that sound like a lecture, and street slang or vulgar expressions.

### 5.7.3 Video voice checklist

**Topic and script**

- Apply the following Rune voice principles:
  - Single intent
  - Clarity
  - Everyday language
  - Friendliness
  - Relatable context

**Title**

- Includes the intent
- Includes keywords for search

**Intro: 10 seconds to set up the issue**

- Put the problem into a relatable context

**Action and sound**

- Keep something happening, both visually and audibly, BUT…
- …maintain an appropriate pace
- Synchronize visuals with voice-over
- Fine to alternate between first and second person
- Repetition of big points is fine

**Visuals**

- Eye is guided through the procedure
  - Smooth, easily trackable pointer motions
  - Judicious callout use
- Appropriate use of motion graphics and/or branding-approved visuals

**Ending**

- Recaps are unnecessary
