# Rune Localization Style Guide: Literary Chinese (文言)

*Locale: `lzh` (ISO 639-3 "Literary Chinese"; ARB locale: `intl_zh_Hant_LZH.arb`) · Script: Traditional Han characters (正體)*

> This is the **Rune** localization style guide for Literary Chinese (文言, `lzh`). It is independently authored and expanded for Rune based on the structure and conventions of the Microsoft Localization Style Guide for Chinese (Traditional) alongside attested community practices (such as *Minecraft: Java Edition*'s `lzh` localization), and is not an official Microsoft publication.

---

## Table of Contents

- [1 Welcome](#1-welcome)
  - [1.1 Reference material](#11-reference-material)
- [2 Rune voice (adapted from Microsoft voice)](#2-rune-voice-adapted-from-microsoft-voice)
  - [2.1 Choices that reflect Rune voice](#21-choices-that-reflect-rune-voice)
    - [2.1.1 Flexibility](#211-flexibility)
    - [2.1.2 Word choice](#212-word-choice)
    - [2.1.3 Word-to-word translation](#213-word-to-word-translation)
    - [2.1.4 Words and phrases to avoid](#214-words-and-phrases-to-avoid)
  - [2.2 Sample voice text](#22-sample-voice-text)
    - [2.2.1 Address the user to take action](#221-address-the-user-to-take-action)
    - [2.2.2 Explanatory text and providing support](#222-explanatory-text-and-providing-support)
    - [2.2.3 Promoting a feature](#223-promoting-a-feature)
    - [2.2.4 Providing how-to guidelines](#224-providing-how-to-guidelines)
- [3 Inclusive language](#3-inclusive-language)
  - [3.1 Avoid gender bias](#31-avoid-gender-bias)
  - [3.2 Accessibility](#32-accessibility)
- [4 Language-specific standards](#4-language-specific-standards)
  - [4.1 Grammar, syntax and orthographic standards](#41-grammar-syntax-and-orthographic-standards)
    - [4.1.1 Abbreviations](#411-abbreviations)
    - [4.1.2 Acronyms](#412-acronyms)
    - [4.1.3 Adjectives](#413-adjectives)
    - [4.1.4 Articles](#414-articles)
    - [4.1.5 Conjunctions](#415-conjunctions)
    - [4.1.6 Contractions](#416-contractions)
    - [4.1.7 Font localization](#417-font-localization)
  - [4.2 Font strings in string table or HTML/XML](#42-font-strings-in-string-table-or-htmlxml)
    - [4.2.1 Dynamics-specific rule for font size strings](#421-dynamics-specific-rule-for-font-size-strings)
    - [4.2.2 Localizing colloquialism, idioms, and metaphors](#422-localizing-colloquialism-idioms-and-metaphors)
    - [4.2.3 Modifiers](#423-modifiers)
    - [4.2.4 Nouns](#424-nouns)
    - [4.2.5 Prepositions](#425-prepositions)
    - [4.2.6 Pronouns](#426-pronouns)
    - [4.2.7 Punctuation](#427-punctuation)
    - [4.2.8 Sentence fragments](#428-sentence-fragments)
    - [4.2.9 Singular and plural](#429-singular-and-plural)
    - [4.2.10 Spacing](#4210-spacing)
    - [4.2.11 Syntax](#4211-syntax)
    - [4.2.12 Verbs](#4212-verbs)
- [5 Localization considerations](#5-localization-considerations)
  - [5.1 Accessibility](#51-accessibility)
  - [5.2 Applications, products, and features](#52-applications-products-and-features)
  - [5.3 Trademarks](#53-trademarks)
  - [5.4 Localization rules for special URLs](#54-localization-rules-for-special-urls)
  - [5.5 Reference materials without translations](#55-reference-materials-without-translations)
  - [5.6 Software considerations](#56-software-considerations)
    - [5.6.1 Arrow keys](#561-arrow-keys)
    - [5.6.2 Error messages](#562-error-messages)
    - [5.6.3 Keyboard shortcuts](#563-keyboard-shortcuts)
    - [5.6.4 Keys](#564-keys)
    - [5.6.5 Numeric keypad](#565-numeric-keypad)
    - [5.6.6 Shortcut keys](#566-shortcut-keys)
    - [5.6.7 Special scenarios](#567-special-scenarios)
    - [5.6.8 User interface](#568-user-interface)
  - [5.7 Voice video considerations](#57-voice-video-considerations)
    - [5.7.1 English pronunciation](#571-english-pronunciation)
    - [5.7.2 Tone](#572-tone)
    - [5.7.3 Video voice checklist](#573-video-voice-checklist)

---

## 1 Welcome

Welcome to the **Rune** Localization Style Guide for Literary Chinese (文言). This guide will help you localize Rune's UI, documentation, and related content in a way that reflects Rune's voice—adapted from Microsoft's voice principles.

Literary Chinese is not a regional variety of a spoken language. It is the written standard used across the Sinosphere from the Han dynasty until the early 20th century, and it is still read and written today in education, scholarship, inscriptions, and by enthusiast communities. Its best-known modern software localization is the community translation of *Minecraft: Java Edition* (locale `lzh`, shown in game as 文言（華夏）), which was added in 1.17.1 Pre-release 2 and released with version 1.17.1 (July 2021), and is maintained on Crowdin. Unless otherwise noted, the "Minecraft practice" cited in this guide refers to that translation.

Before you dive in:

- Make sure you understand the key tenets of Rune's voice (adapted from Microsoft voice).
- Familiarize yourself with the recommended style references in Literary Chinese.
- Remember that the reader is a modern user. The goal is text that reads as good, plain Literary Chinese (淺近文言) **and** can be operated without hesitation. Elegance never outranks clarity.

### 1.1 Reference material

Unless this style guide or the project glossary provides alternative instructions, use the orthography, grammar and terminology in the following publications.

Note: No Microsoft Language Portal / Microsoft Terminology data exists for `lzh`. Where this guide says "approved terminology," it means the project glossary built according to section 2.1.2. Where no `lzh` term exists, start from the approved Chinese (Traditional, zh-TW) term and adapt it as described in this guide.

**Normative references**

Adhere to these normative references. When more than one solution is possible, consult the other topics in this style guide for guidance.

1. Online Reference Materials by the Ministry of Education, R.O.C. (中華民國教育部; formerly compiled by its National Languages Committee, 國語推行委員會):
    - Revised Mandarin Chinese Dictionary (《重編國語辭典修訂本》): https://dict.revised.moe.edu.tw (character forms, word meanings, readings)
    - Dictionary of Chinese Idioms (《成語典》): https://dict.idioms.moe.edu.tw (idioms and allusions, see 4.2.2)
    - Revised Handbook of Punctuation (《重訂標點符號手冊》修訂版): https://language.moe.gov.tw/001/Upload/FILES/SITE_CONTENT/M0001/HAU/Revised_Handbook_of_Punctuation.pdf (punctuation forms and usage, see 4.2.7; the rules in this style guide have higher priority if there is a discrepancy)
    - Standard Form of National Characters (《常用國字標準字體表》 and related tables): use these glyph forms, e.g. 為 not 爲, 裡 not 裏 (see 2.1.4).
2. Project glossary for the product (for Minecraft, the community glossary maintained by the 文言 translation team on Crowdin). Approved glossary terms take precedence over the general recommendations in 2.1.2.

**Informative references**

These sources may provide supplementary and background information.

1. Classical Chinese Wikipedia style policy (維基大典:章法): https://zh-classical.wikipedia.org/wiki/維基大典:章法 (traditional characters only; Taiwan/Hong Kong-style full-width punctuation ， 。 、 ？ ！ 《 》 〈 〉 「 」; care with characters merged in simplified Chinese).
2. 維基大典語文商榷 (Wikiversity discussion of language problems in Classical Chinese Wikipedia): https://zh.wikiversity.org/wiki/維基大典語文商榷 (vernacular intrusions and how to correct them; source of several examples in 2.1.4 and 4.2.11).
3. Minecraft Literary Chinese language files (`assets/minecraft/lang/lzh.json`, `assets/realms/lang/lzh.json`), e.g. via https://mcasset.cloud/26.4-pre-1/assets/minecraft/lang/lzh.json: the largest body of attested `lzh` UI strings.
4. Founder's article on the Minecraft 文言 project, 《文言文加入Minecraft Java版——项目创始人的话》: https://www.bilibili.com/read/cv11957511 (principles: traditional script, no obscure characters for their own sake, glossary-driven, Yan Fu's translations and the Chinese Text Project as sources for coinages).
5. W3C, Requirements for Chinese Text Layout (clreq): https://www.w3.org/TR/clreq/ (punctuation position, Han–Western spacing, vertical layout).
6. 中華人民共和國國家標準 GB/T 15834-2011《標點符號用法》 and the punctuation conventions of modern critical editions of classical texts (e.g. Zhonghua Book Company's 古籍校點 practice): for background on 專名號 and 書名號 in classical texts only. Do not apply its corner-positioned glyphs or the simplified script.
7. Chinese Text Project (中國哲學書電子化計劃): https://ctext.org (attestation of classical usage), together with standard grammars such as 王力《古代漢語》 and 楊伯峻《古漢語虛詞》.
8. National Academy for Educational Research, academic terms and bilingual glossaries (樂詞網): https://terms.naer.edu.tw/ (modern technical terms to start from before adapting).
9. MediaWiki localization for `lzh` (MessagesLzh.php): https://doc.wikimedia.org/mediawiki-core/master/php/MessagesLzh_8php.html (fallback chain zh-hant, zh, zh-hans; date format Y年n月j日 （l）, i.e. with the weekday; Han-decimal digits 〇一二⋯九 by default).

## 2 Rune voice (adapted from Microsoft voice)

Rune's product personality comes through in our voice and tone—what we say and how we say it. Inspired by Microsoft's Fluent design and voice principles, Rune's user experience hinges on crisp simplicity.

Three principles form the foundation of our voice:

- **Warm and relaxed:** We're natural. Less formal, more grounded in honest conversations. Occasionally, we're fun. (We know when to celebrate.)
- **Crisp and clear:** We're to the point. We write for scanning first, reading second. We make it simple above all.
- **Ready to lend a hand:** We show users we're on their side. We anticipate their real needs and offer helpful information at just the right time.

Rune's voice targets a broad set of listeners and users, from audiophiles and power users to casual listeners. Although content might be different for different audiences, the core voice principles are the same. However, keeping the audience in mind is essential: use technical terms where precision is needed, and use common, everyday words for general consumer UI.

These key elements of Rune's voice extend across Rune content for all language locales. For each language, the specific choices in style and tone that produce this voice are different.

### 2.1 Choices that reflect Rune voice

Translating Literary Chinese in a way that reflects Rune's voice means choosing words and grammatical structures that reflect the same style as the source text. It also means considering the needs of the audience and the intent of the text.

For Literary Chinese, "warm and relaxed" does not mean colloquial. Vernacular (白話) words and particles are never used. Instead, Rune's voice is achieved through **淺近文言**: plain, short, well-formed Literary Chinese in the manner of good letters and notes (尺牘、筆記), not the dense style of pre-Qin philosophy, not the parallel prose of 駢文, and not modern bureaucratic 公文體. Literary Chinese is naturally terse; use that to be crisp and clear.

The general style should be clear, friendly and concise. Use the kind of Literary Chinese a cultivated writer would use in a friendly note, as opposed to stiff, ornate or deliberately archaic language.

When you are localizing source text written in Rune's voice, feel free to choose words that aren't standard translations if you think that's the best way to stay true to the intent of the source text.

Because Rune's voice uses a more conversational style, literally translating the source text may produce target text that is not relevant to customers. To guide your translation, consider the intent of the text and what the customer needs to know to successfully complete the task.

The end users are of all ages and genders. Do not use any term or expression that is discriminating. Many classical terms for groups of people carry contempt (e.g. 夷、狄、蠻、胡虜 for foreigners; 瞽、聾、跛 for people with disabilities); see section 3. Wording and tone in the translated text should not be discriminating against gender, age, race, occupation, religion, political belief, political party, national origin, geography, the rich, the poor, as well as the disabled.

Omit the second person pronoun whenever the sentence is clear without it, which is the normal classical usage. When a pronoun is needed, use the respectful **君** for "you." **汝** is acceptable in games and playful content (it is the most common form in Minecraft, e.g. 汝之領域). Do not use 爾 (curt), 卿 (spoken by a superior), 子 (ambiguous in UI), or the vernacular 你/您.

Example:

| English | Translation |
| --- | --- |
| You are now connected to the Internet. | 已連網際網路矣。 |
| Would you like to continue? | 君欲續乎？ |

#### 2.1.1 Flexibility

It's important for translators to modify or re-write translated strings so that they are more appropriate and natural to Literary Chinese readers. To do so, try to understand the whole intention of the sentences, paragraphs, and pages, and then re-write just like you are writing the contents yourselves. It will make the contents more perfect for Literary Chinese users. Sometimes, you may need to remove any unnecessary contents.

| English example | Literary Chinese example | Comments |
| --- | --- | --- |
| Meet Windows. | 識 Windows | A two-character verb phrase is enough. |
| Drum roll... | 少待⋯⋯ | Literal 擊鼓 would puzzle the reader; translate the intent ("please wait a moment"). |
| All 3 records were created successfully. | 三錄皆成。 | 皆 already means "all"; 全部三筆紀錄皆已成功建立 is vernacular and redundant. |

#### 2.1.2 Word choice

**Terminology**

Use approved terminology from the project glossary where applicable, for example for key terms, technical terms, and product names. Build and extend the glossary with the following principles (adapted from Minecraft practice and 維基大典 policy):

1. **Keep established modern compounds** that do not conflict with classical grammar (電腦、伺服器、網際網路、密碼、應用程式). Do not invent pseudo-archaic replacements such as 計數之機 for "computer."
2. **Use an attested classical word** when one exists and fits exactly (畢 for "Done," 善 for "OK," 刪 for "Delete").
3. **Coin from classical morphemes** only when 1 and 2 fail; prefer transparent coinages over obscure ones. Good models are Yan Fu's (嚴復) translations and existing community coinages (生界 "world," 獨戲/眾戲 "singleplayer/multiplayer" in Minecraft).
4. **Do not use obscure or rare characters for their own sake.** If a typical user would need a dictionary, choose another word. For example, Minecraft Realms uses 剓 for "Delete"; in new content prefer 刪.
5. **Keep the English** only when there is no workable Chinese term and the item is a name or code (see 4.1.2 and 5.2).

**Short word forms and everyday words**

Source text written in US English following Rune's voice prefers the short, simple words spoken in everyday conversations. In English, shorter words are generally friendlier and less formal. Short words also save space on screen and are easier to read quickly. Precise, well-chosen words add clarity, but it is important to be intentional about using everyday words that customers are accustomed to.

In Literary Chinese, monosyllabic words are the norm (存 rather than 儲存, 刪 rather than 刪除). Use them for buttons and commands, where space is tight. In running text, keep a disyllabic word if the single character would be ambiguous (e.g. keep 設定, because 設 alone is also "suppose").

| en-US source term | Literary Chinese word | Literary Chinese word usage |
| --- | --- | --- |
| PC | 電腦 | OK to use when talking about "personal computer." For example, use "君之電腦" instead of "君之 PC." |
| app | 應用程式 | Use 程式 alone where space is tight. |
| Done | 畢 | Attested in Minecraft (`addServer.add`, `mco.configure.world.buttons.done`). |
| OK | 善 | Attested in Minecraft (`mco.gui.ok`). 可 is also acceptable. |
| Yes / No | 然 / 否 | Minecraft uses 然 / 弗許 for Agree / Disagree. |
| Accept / Reject | 受 / 拒 | Attested in Minecraft. |
| Enabled / Disabled | 既啟 / 既禁 | Attested in Minecraft. |
| Settings | 設定 | 置設 is attested in Minecraft (協器置設); either may be used, but be consistent within a product. |
| world (game) | 生界 | Minecraft community term. |
| Cancel | 取消 | Keep the established modern compound; 罷 is too terse to be clear on a button. |
| Customer service | 客服 | Keep the established short form. |

#### 2.1.3 Word-to-word translation

To achieve a fluent translation, word-to-word translation should be avoided. If texts are translated directly without overall understanding of the paragraph or the page, the contents will not be natural and even ridiculous. And our customers will not come again. Strict word-to-word translation would make the tone stiff and unnatural. Thus, it is paramount to check the source text in the live pages in order to avoid translating simply a list of strings without context. The text may be split into different sentences if necessary, simplified. Sometimes you can omit descriptors to make the text snappier.

A special risk in Literary Chinese is "vernacular in classical clothing": translating into Modern Chinese first and then replacing 的 with 之. The result keeps vernacular word order and wordiness. Translate from the meaning, not from a Modern Chinese draft.

| English text | Correct Literary Chinese translation | Incorrect Literary Chinese translation |
| --- | --- | --- |
| For surfing the web with lightning speed … | 欲疾覽網頁⋯⋯ | 為了要於網頁之上以閃電之速衝浪⋯⋯ |
| Your life, connected through the cloud | 君之生，藉雲端而相連 | 君之生活，透過雲端連接 |
| ...is configured to run... | ...設以運行... | ...運行之設定... |

#### 2.1.4 Words and phrases to avoid

Rune's voice avoids an unnecessarily formal tone. For Literary Chinese there are two opposite errors to avoid: **vernacular words** that break the register, and **over-archaic or showy words** that hinder understanding. Use 請 as necessary to make an instruction polite and clear (請再試之). Use 君 rather than 汝 for "you" outside of games; use 諸君 (not 君等) when addressing several users.

Vernacular words to replace:

| en-US source | Literary Chinese old word/phrase (vernacular, avoid) | Literary Chinese new word/phrase |
| --- | --- | --- |
| 's / of | 的 | 之 (or omit) |
| (completed action) | 了 | 矣 / 已 / 既 |
| ? (yes/no question) | 嗎 / 呢 | 乎 / 否 / 歟 |
| this / that | 這 / 那 | 此、是 / 彼 |
| (plural) | 們 | 諸、眾 / 等 (or omit) |
| don't have / haven't | 沒有 | 無 / 未 |
| don't (imperative) | 不要 / 別 | 勿 / 毋 |
| very | 很 / 非常 | 甚 / 頗 |
| all | 都 / 全部 | 皆 / 悉 |
| be (copula) | 是 (as a copula only; the classical demonstrative 是 "this" is fine) | ⋯⋯者⋯⋯也 / 乃 / 為 |
| (passive) | 被 | 見 / 為⋯⋯所 (or rephrase in the active voice, see 4.2.11) |
| Don't need to | 不需要 / 毋需 | 無須 / 不必 |

Over-archaic or showy words to avoid:

| Avoid | Use | Reason |
| --- | --- | --- |
| 乎哉、也夫、矣乎 stacked at the end of a sentence | one particle: 乎 / 也 / 矣 | Stacked particles read as parody. |
| Rare characters and variants: 剓、爲、裏、峯、羣 | 刪、為、裡、峰、群 | Use Ministry of Education standard forms (1.1). Minecraft text uses 爲 (e.g. 以四陶片合爲飾甕); do not copy this. |
| Imperial or archaic forms of address: 朕、寡人、陛下、汝曹、爾等 | 吾 / 吾等; 君 / 諸君 | Wrong relationship to the user. |
| Allusions that require a commentary (僻典) | plain wording | See 4.2.2. |
| Simplified forms that merge two traditional characters: 云/雲、里/裡、发/發/髮 | the correct traditional character | Wrong character, not just wrong style. |

### 2.2 Sample voice text

The source and target phrase samples in the following sections illustrate the intent of Rune's voice (adapted from Microsoft voice).

#### 2.2.1 Address the user to take action

In most cases, adding 請 before an imperative verb will make the voice more polite and the meaning clearer. For example, translating "Input password" as "請輸密碼" is better than "輸密碼." For buttons and commands, use the bare verb without 請 (存, 刪, 畢).

| US English | Literary Chinese target | Explanation |
| --- | --- | --- |
| The password isn't correct, so try again. Passwords are case-sensitive. | 密碼有誤，請再試之。密碼別大小寫。 | The user has entered an incorrect password so provide the user with a short and friendly message with the action to try again. |
| This product key didn't work. Check it and try again. | 此產品金鑰無效，請核之而再試。 | The user has entered incorrect product key. The message casually and politely asks the user to check it and try again. |
| All ready to go | 萬事俱備矣 | Casual and short message to inform user that setup has completed, ready to start using the system. A familiar idiom adds warmth. |
| Would you like to continue? | 君欲續乎？ | Use of the second person pronoun "you" to politely ask the user if they would like to continue. |
| Give your PC a name—any name you want. If you want to change the background color, turn high contrast off in PC settings. | 請為君之電腦命名，名隨君意。若欲易其底色，請於「電腦設定」中閉高對比。 | Address the user directly using second person pronoun to take the necessary action. |

#### 2.2.2 Explanatory text and providing support

| US English | Literary Chinese target | Explanation |
| --- | --- | --- |
| The updates are installed, but Windows 10 Setup needs to restart for them to work. After it restarts, we'll keep going from where we left off. | 更新既裝，然 Windows 10 安裝程式須重啟，更新乃得行。重啟之後，吾等將自中輟之處續之。 | The language is natural, the way people write. In this case voice is reassuring, letting the user know that we're doing the work. Use of "we" (吾等) provides a more personal feel. |
| If you restart now, you and any other people using this PC could lose unsaved work. | 若今重啟，君與他人之用此電腦者，或失其未存之作。 | Voice is clear and natural informing the user what will happen if this action is taken. The ⋯⋯者 construction replaces a long English relative clause. |
| This document will be automatically moved to the right library and folder after you correct invalid or missing properties. | 君正其無效或闕失之屬性後，此文件將自移至相應之文件庫與資料夾。 | Voice talks to the user informatively and directly on the action that will be taken. |
| Something bad happened! Unable to locate downloaded files to create your bootable USB flash drive. | 有變！不得所下載之檔，無以製可開機之 USB 隨身碟。 | Without complexity and using short sentences inform the user what has happened. |

#### 2.2.3 Promoting a feature

| US English | Literary Chinese target | Explanation |
| --- | --- | --- |
| Picture password is a new way to help you protect your touchscreen PC. You choose the picture—and the gestures you use with it—to create a password that's uniquely yours. | 圖片密碼者，護觸控電腦之新法也。擇一圖，並定施於其上之手勢，以成君獨有之密碼。 | Avoid use of the dash and replace it with commas or parentheses instead. The ⋯⋯者⋯⋯也 definition pattern is natural for introducing a feature. You can also start a new sentence. |
| Let apps give you personalized content based on your PC's location, name, account picture, and other domain info. | 許應用程式依君電腦之所在、名、帳戶圖片及網域諸訊，予君專屬之內容。 | Promoting the use of apps. Depending on the context of the string we can add some more familiarity to the text by using everyday words for e.g. PC. |

#### 2.2.4 Providing how-to guidelines

| US English | Literary Chinese target | Explanation |
| --- | --- | --- |
| To go back and save your work, click Cancel and finish what you need to. | 欲返而存所作，請擇「取消」，畢其所當為。 | Short and clear action. The pronoun is omitted because the subject is obvious. |
| To confirm your current picture password, just watch the replay and trace the example gestures shown on your picture. | 欲驗今之圖片密碼，但觀其重播，循圖上所示之手勢描之可也。 | Voice is simple and natural. The user isn't overloaded with information; we tell them only what they need to know to make a decision. |
| It's time to enter the product key. When you connect to the Internet, we'll activate Windows for you. | 請輸產品金鑰。俟君連網際網路，吾等將為君啟用 Windows。 | Speak to the user directly and naturally using second person pronoun "you" on clear actions to enter the product key. |

## 3 Inclusive language

Rune reaches listeners around the globe, so it's critical that all our communications are inclusive and diverse. These guidelines provide examples on how to use inclusive language and avoid habits that may unintentionally lead to marginalization, offense, misrepresentation, or the perpetuation of stereotypes.

**General guidelines**

Comply with local language laws.

**Use plain language.** Use straightforward, concrete, and familiar words. Plain and accessible language will help people of all learning levels and abilities. In Literary Chinese this means preferring common words over learned ones, and several clear words over one allusion or rare character.

**Be mindful when you refer to various parts of the world.** If you name cities, countries, or regions in examples, make sure they're not politically disputed. In examples that refer to several regions, use equivalent references—for example, don't mix countries with states or continents. Do not use historical place names that imply a political claim (e.g. dynastic names for present-day states) in place of current names.

**In text and images, represent diverse perspectives and circumstances.** Depict a variety of people from all walks of life participating fully in activities. Show people in a wide variety of professions, educational settings, locales, and economic settings.

**Don't generalize or stereotype people by region, culture, age, or gender,** not even if the stereotype is positive. For example, when representing job roles, choose names that reflect a variety of gender identities and cultural backgrounds.

**Don't use profane or derogatory terms.** The classical lexicon contains many terms that were neutral in their time but are derogatory today; do not use them.

**Don't use slang that could be considered cultural appropriation.**

**Don't use terms that may carry unconscious racial bias or terms associated with military actions, politics, or controversial historical events and eras.**

| Use this (English) | Not this (English) | Use this (Literary Chinese) | Not this (Literary Chinese) |
| --- | --- | --- | --- |
| primary/subordinate | master/slave | 主/從 | 主/奴 |
| blocklist/allowlist | blacklist/whitelist | 禁單/許單 | 黑名單/白名單 |
| perimeter network | demilitarized zone (DMZ) | 周邊網路 | 非軍事區（DMZ） |
| stop responding | hang | 無應 | 死當 |
| colleagues; everyone; all | guys; ladies and gentlemen | 諸君; 同仁; 眾 | 諸公; 先生女士 |
| parent | mother or father | 親 / 家長 | 父母之一 |
| foreigner; people from other countries | foreign devil; barbarian | 外邦之人; 異國之人 | 夷狄; 蠻夷; 胡虜; 番鬼 |
| migrant worker | foreign labor | 移工 | 外勞; 傭夷 |

### 3.1 Avoid gender bias

Use gender-neutral alternatives for common terms. Avoid the use of compounds containing gender-specific terms.

The table below contains examples of gender-biased words or compounds that should be avoided in Literary Chinese and the alternative that should be used to promote gender-inclusivity.

| Use this | Not this | Comments |
| --- | --- | --- |
| 人皆知之 | 婦孺皆知 | Avoid making generic references to women and children as the least informed. |
| 人人有責 | 匹夫有責 | 匹夫 refers to men; the general meaning is everyone. |
| 售者 | 男賈 / 女賈 | Avoid specifically indicating gender. |
| 書記 | 女史 (for "secretary") | Avoid assuming the gender of a role. |
| 淺見 | 婦人之見 | Derogatory toward women. |

When presenting generalization, use plural noun forms (for example, 諸君, 眾, 人人).

Literary Chinese has a natural advantage here: its third-person pronouns **其、之、彼** are gender-neutral. Don't use gendered pronouns (她/他, 她們/他們) in generic references; they are vernacular in any case. Instead:

- Rewrite to use the second or third person (君 or 其).
- Use 其 instead of a possessive pronoun (for example, 其文件 instead of 他的文件).
- Refer to a person's role (讀者 (reader), 員工 (employee), 顧客 (customer), or 客戶 (client)).
- Use 人 or 者 (e.g. 使用者, 作者).

| Use this (English) | Not this (English) | Use this (Literary Chinese) | Not this (Literary Chinese) |
| --- | --- | --- | --- |
| A user with the appropriate rights can set other users' passwords. | If the user has the appropriate rights, he can set other users' passwords. | 使用者有其權，則得設他使用者之密碼。 | 若使用者有適當權限，他能設他使用者之密碼。 |
| Developers need access to servers in their development environments, but they don't need access to the servers in Azure. | A developer needs access to servers in his development environment, but he doesn't need access to the servers in Azure. | 開發者須存取其開發環境之伺服器，然無須存取 Azure 之伺服器。 | 開發者須存取他的開發環境之伺服器，然他無須存取 Azure 之伺服器。 |
| When the author opens the document … | When the author opens her document … | 作者啟其文件時⋯⋯ | 作者啟她之文件時⋯⋯ |

When you're writing about a real person, use the pronouns that the person prefers, whether it's 其, 彼, or a gendered form such as 他 or 她 where the person uses it. In Literary Chinese the neutral 其/彼 is always grammatical, so it is rarely necessary to mark gender at all.

Note: Gender-neutral language should be used in new products and content going forward, but it's acceptable that we don't update all existing or legacy material.

### 3.2 Accessibility

Rune is built to empower everyone, including people with disabilities, to enjoy and manage their music effortlessly.

Focus on people, not disabilities. Don't use words that imply pity, such as 患 or 苦於. The preferred option is not to mention a disability unless it's relevant. Never use classical words that define a person by a disability (瞽者、聾子、跛者、殘廢、廢人).

| Use this (English) | Not this (English) | Use this (Literary Chinese) | Not this (Literary Chinese) |
| --- | --- | --- | --- |
| person with a disability | handicapped; the disabled | 身心障礙者 | 殘廢; 廢人; 殘障之人 |
| person without a disability | normal person; healthy person | 非身心障礙者 | 常人; 全人 |
| person with hearing loss; person with deafness | hearing impaired | 聽障者 | 聾子; 聾者 |
| person who is blind; person with low vision | the blind | 視障者 | 瞽者; 盲者 |
| quick check; confidence check | sanity check | 速檢 | 健全之檢 |

Use generic verbs that apply to all input methods and devices. In procedures and instructions, avoid verbs that don't make sense with alternative input methods used for accessibility.

| Use this (English) | Not this (English) | Use this (Literary Chinese) | Not this (Literary Chinese) |
| --- | --- | --- | --- |
| Select | Click | 擇 / 選 | 擊 / 點 |

Note: Minecraft uses 擊 for "press" (擊Enter以啟復辭). 擊 or 按 is correct for a physical key; for UI elements, prefer 擇.

Keep paragraphs short and sentence structure simple—aim for one verb per clause. Read text aloud and imagine it spoken by a screen reader. Literary Chinese read aloud by a screen reader is harder to follow than in print, because many monosyllables are homophones in Mandarin; if a sentence is ambiguous when heard (e.g. 是 / 事 / 試), rephrase it.

Spell out words like and, plus, and about. Screen readers can misread text that uses special characters like the ampersand (&), plus sign (+), and tilde (~).

| Use this | Not this |
| --- | --- |
| 請擇加號 | 請擇+ |
| 甲與乙 | 甲&乙 |

## 4 Language-specific standards

This part of the style guide contains information and guidelines specific to Literary Chinese.

### 4.1 Grammar, syntax and orthographic standards

This section includes information on how to apply the general language and syntax rules to Rune's UI, online content, and documentation.

#### 4.1.1 Abbreviations

**Common abbreviations**

You might need to abbreviate some words in the UI (mainly buttons or options names) due to lack of space. This can be done in the following ways:

Literary Chinese words do not generally use abbreviations; because the language is already largely monosyllabic, shortening is done by choosing the single-character form of a word (刪除 → 刪, 儲存 → 存). When dealing with English abbreviations, please apply the following general rules:

- Use of abbreviation is based on English source text.
- Abbreviation should not contain a space.
- Use a non-breaking space (Ctrl+Shift+空格鍵) in any abbreviation to avoid having one letter move to the beginning of the next line.
- English abbreviation of months and days of the week are as follows;

    Month: Jan, Feb, Mar, Apr, May, Jun, Jul, Aug, Sep, Oct, Nov, Dec

    Days of the week: Mon, Tue, Wed, Thu, Fri, Sat, Sun

List of common abbreviations:

| Expression | Acceptable abbreviation |
| --- | --- |
| Mon, Tue, Wed, Thu, Fri, Sat, Sun | 一、二、三、四、五、六、日 (from 週一至週日) |
| Jan … Dec | 一月至十二月 |

Do not use the traditional month names (正月、臘月) or the earthly-branch hours (子時、丑時) in functional UI: they belong to the lunisolar calendar and do not match the Gregorian values the software shows. They may be used in decorative or marketing content.

Don't abbreviate such words as follows:

- Do not abbreviate Microsoft as MS when Microsoft is a part of product names.
- Do not abbreviate Visual Studio as VS in product names.
- Do not abbreviate operating system names.

#### 4.1.2 Acronyms

Acronyms are words made up of the initial letters of major parts of a compound term. Some well-known examples are WYSIWYG (What You See Is What You Get), DNS (Domain Name Server) or HTML (Hypertext Markup Language).

Literary Chinese words do not generally use acronyms. When dealing with English acronyms, please apply the following general rules:

- If an acronym is used alone, please leave it as it is. (Don't add the full name even the full name is well known.)
- If an acronym goes after a full name, please follow the format: Literary Chinese (English acronym)

Example:

| English Text | Error Example | Correct Example |
| --- | --- | --- |
| HID | 人機介面裝置（HID） | HID |
| Human Interface Device, HID | HID，人機介面裝置 | 人機介面裝置（HID） |
| Human Interface Device, HID | 人機介面裝置（Human Interface Device，HID） | 人機介面裝置（HID） |

- If an acronym is used in title, do not write the full spelling of the acronym.
- Acronym letters should be all uppercased unless the source text uses lowercase officially (like "IPv4") or otherwise specified in the project glossary.
- If "s" is added at the end of English acronym, meaning plural, "s" should be dropped when localizing into Literary Chinese.

Example:

| English Text | Error Example | Correction |
| --- | --- | --- |
| several IFSs | 數 IFSs | 數 IFS |
| three OEMs | OEMs 三家 | OEM 三家 |

**Localized acronyms**

Here are some commonly translated acronyms.

Example:

| Source text | Target |
| --- | --- |
| AM | 午前 |
| PM | 午後 |
| ID | ID / 識別碼 |

Note: 午前/午後 is preferred over the vernacular 上午/下午. ID is commonly kept in English (Minecraft: 無效ID); use 識別碼 when a Chinese term reads better in context, and be consistent within a product.

**Unlocalized acronyms**

Here are some commonly unlocalized acronyms.

Example:

| Source Text | Target |
| --- | --- |
| HDMI | HDMI |
| MB | MB |
| GB | GB |
| NBT | NBT |

#### 4.1.3 Adjectives

**Possessive adjectives**

The frequent use of possessives is a feature of English language. However in Literary Chinese, avoid translating every possessive adjective, even if it is present in English. Where a possessive is needed, 其 ("its/their/his/her") is often more natural than 君之 or 彼之.

Example:

| Source | Preferred Target | Avoid |
| --- | --- | --- |
| Your organization may customize your My Site or limit the changes you can make to it—for more information, see the person who manages My Sites for your organization. | (+) 君之組織或自訂「我的網站」，或限其可改者；詳情請詢組織中司「我的網站」者。 | (-) 君之組織可自訂君之「我的網站」，或限制君可對其所作之更改；欲知詳情，請詢君之組織中管理「我的網站」之人。 |

Also, avoid using too many 之 in a sentence. Overusing 之 is the Literary Chinese equivalent of overusing 的 in Modern Chinese. If the meaning is not affected, omit 之 for readability, especially between short, tightly bound words (伺服器名, not 伺服器之名, in a button; either is fine in running text).

Example:

| Source | Preferred target | Avoid |
| --- | --- | --- |
| The BTSLIBinterop.jar file is generated by the EnterpriseOne system by following the instructions included in the Installation Guide for the adapters. | (+) BTSLIBinterop.jar 檔者，EnterpriseOne 系統依配接器《安裝指南》所載之指示而生。 | (-) BTSLIBinterop.jar 之檔，乃由 EnterpriseOne 之系統依配接器之《安裝指南》之指示所生成者。 |

In most situations, a verbose 之 can be left out by syntactic approaches, for example by using 其 or a ⋯⋯者 phrase. Never chain three or more 之 in one noun phrase.

Example:

| Source | Preferred target | Avoid |
| --- | --- | --- |
| Add a page to My Content on your My Site. | (+) 增一頁於「我的網站」中「我的內容」。 | (-) 增一頁於君之「我的網站」之「我的內容」之中。 |

#### 4.1.4 Articles

For most cases, there is no need to translate articles into Literary Chinese for fluency and conciseness.

But if it is important to emphasize the noun so that the reader does not get confused, then it is suggested to translate the articles: "a/an" as 一, and "the/this" as 此 or 是. 其 can stand for "the" when the noun has already been mentioned.

Example:

| Source | Preferred Target | Avoid | Comment |
| --- | --- | --- | --- |
| Alternatively, you can create a new permission level to contain a specific set of permissions that you specify. | (+) 亦可新立權限等級，使含君所定之一組權限。 | (-) 亦可新立權限等級，使含君所定之特定權限組。 | 特定權限組 might mislead the readers to think there are "more than one set of permissions". Therefore, "a" is translated as 一組. |

**Unlocalized feature names**

Rune product names, third-party product names, and non-translated feature names are used without definite or indefinite articles in English. In Literary Chinese, we use the same names as English.

**Localized feature names**

Do not contain any article in translated feature names.

**Articles for English borrowed terms**

When faced with an English loan word used in Rune or related software, consider the following options:

- **Motivation:** Does the English word have any formally motivated features that would allow a straightforward integration into the noun system of Literary Chinese (for example, a clear head noun such as 器、檔、鍵)?
- **Analogy:** Is there an equivalent Literary Chinese or Chinese (Traditional) term whose form could be used?
- **Frequency:** Is the term used in other technical documentation? If so, what form is used most often?

The internet may be a helpful reference here.

Always consult the project glossary to confirm the use of a new loan word and its proper form to avoid inconsistencies.

#### 4.1.5 Conjunctions

In Rune's en-US source voice, use of conjunctions is another way to help convey a conversational tone. Starting a sentence with a conjunction can be used to convey an informal tone and style.

For Literary Chinese, it is the same as for en-US. Depending on the choice of conjunctions, tones can be changed from stiff to natural. Prefer the plain, common conjunctions (若、然、故、而) over the rarer or more formal ones (倘、苟、設、使、是以).

| English source text | Literary Chinese old use of conjunctions | Literary Chinese new use of conjunctions |
| --- | --- | --- |
| If you need to convert the database, do one of the following: | 倘需轉換資料庫，則請行下列諸事之一： | 若須轉換資料庫，請擇一而行： |
| if | 倘 / 苟 / 設使 | 若 / 如 |
| but | 然而 / 顧 | 然 / 而 |
| and | 暨 | 與 / 及 / 而 (between verbs) |
| or | 抑或 | 或 (in statements) / 抑 (in questions) |
| so, therefore | 是以 / 職是之故 | 故 |

#### 4.1.6 Contractions

In Rune's en-US source voice, the use of contractions helps to convey a conversational tone and are used whenever possible. Use of short forms helps convey a natural tone in Literary Chinese as well; Literary Chinese already prefers short forms, so the "contracted" column is the default.

| English source text | Literary Chinese long form | Literary Chinese contracted form |
| --- | --- | --- |
| Just in case | 以防萬一 | 以備 |
| in a nutshell | 總而言之 | 要之 |
| But | 但是 / 不過 | 但 / 然 |
| already | 已經 | 已 |
| immediately | 立刻 / 馬上 | 即 |
| because … so … | 因為⋯⋯所以⋯⋯ | 以⋯⋯故⋯⋯ |

#### 4.1.7 Font localization

**Dealing with Bold and Italic style**

- Bold and Italic style should be avoided for Literary Chinese characters. For example, Italic style should be removed for localized book name and 《》 must be used to quote the book name:

    Eng: For more information, see *Office 365 Migration Guide*.
    Wrong Lzh: 詳見*《Office 365 移轉指南》*。
    Correct Lzh: 詳見《Office 365 移轉指南》。

**Exception:**

Bold style for headings should be kept as-is.

| Source | Literary Chinese | Notes |
| --- | --- | --- |
| **Heading 1** Paragraph Text Paragraph Text **Heading 2** Paragraph Text Paragraph Text | **標題一** 段落文字段落文字 **標題二** 段落文字段落文字 | Bold headings should be kept as-is. |

Bold style for emphasis purpose in strings should be kept as-is.

Example:

Eng: The user can't be removed **once** all other users are removed.
Wrong Lzh: 他使用者盡除之前，「不可」除此使用者。
Correct Lzh: 他使用者盡除之前，**不可**除此使用者。

- Bold style for user input should be kept as-is.

    Eng: Type **a:\setup**
    Wrong Lzh: 輸a:\setup
    Correct Lzh: 輸 **a:\setup**

- Italic style for placeholders should be replaced with BOLD style.

    Eng: Type *password*
    Wrong Lzh: 輸*密碼*
    Correct Lzh: 輸**密碼**

- For UI terms in documentation and online help, move the UI out of the `<bold>`, `<italic>` or `<ui>` tags, and enclose it with full-width corner brackets (「」). For example:

    Eng: Click **Open** to open it.
    Wrong Lzh: 擇 [開] 以開之。
    Correct Lzh: 擇「開」以開之。

    Note: Chinese (Traditional) uses half-width square brackets for UI terms. Literary Chinese uses 「」 instead, following Minecraft practice (e.g. 尋元「%2$s」於類「%1$s」未成) and the fact that 「」 is the standard quotation mark in classical text editions.

**Exception:**

- Placeholder in UI, which will be replaced by actual text or text input by user in runtime. In such case, replace Italic style with Bold style per previous instruction. For example:

    Eng: If your server is located, the **Log on to *&lt;YourServerName&gt;*** page is displayed.
    Wrong Lzh: 若得君之伺服器，則見「登入<君之伺服器名>頁」。
    Correct Lzh: 若得君之伺服器，則見「登入**<君之伺服器名>**」頁。 (no space, because the placeholder is replaced with Chinese text; see 4.2.10)

### 4.2 Font strings in string table or HTML/XML

- If you're instructed to use a specific font in translation, follow the instructions.
- Literary Chinese has no fonts of its own; it uses Traditional Chinese fonts. Many platforms do not map the language tag `lzh` to Traditional Chinese fonts automatically, and may fall back to Simplified Chinese or Japanese glyph forms. Always name a Traditional Chinese font explicitly rather than relying on language-based fallback.
- If the resource ID doesn't contain "font-family" (or "fontfamily") and there is only one font in the source string, replace it with the Microsoft JhengHei UI font. For example, Segoe UI => Microsoft JhengHei UI.

    Exception: Segoe UI Semilight => Microsoft JhengHei UI Semilight

- If the resource ID contains "font-family" (or "fontfamily") or two or more fonts are used in source string, add Microsoft JhengHei UI, Microsoft JhengHei, 新細明體 in front of the English fonts and leave English fonts unchanged. For example, Segoe UI, Verdana, Tahoma, Arial => Microsoft JhengHei UI, Microsoft JhengHei, 新細明體, Segoe UI, Verdana, Tahoma, Arial. Except in the following cases:

    Replace console fonts (Consolas, Lucida Console) with "細明體".

- For Windows binaries: follow the per-binary font rules of the Chinese (Traditional) style guide unchanged.
- For decorative or marketing content where a classical look is wanted, a Kai (楷書) or Song/Ming (明體) typeface such as DFKai-SB (標楷體) may be used, provided that it covers all characters in the text. Never use such fonts for UI strings.

For an updated string, keep font unchanged unless to correct font name.

**Font size strings**

| Source | Target |
| --- | --- |
| Equal or less than 8 (pt.) | 9pt |
| Equal or greater than 9 | Source (no change) |

#### 4.2.1 Dynamics-specific rule for font size strings

For Literary Chinese, local fonts should be used to well display characters. Use the same ClearType font as Chinese (Traditional): Microsoft JhengHei. Italic style in English sentences should be replaced by normal style. Bold style is allowed unless there are UI display issues.

#### 4.2.2 Localizing colloquialism, idioms, and metaphors

Rune's voice allows for the use of culture-centric colloquialisms, idioms and metaphors (collectively referred to "colloquialism").

Choose from the following options to express the intent of the source text appropriately.

- Do not attempt to replace the source colloquialism with a Literary Chinese idiom (成語) or allusion (典故) that fits the same meaning of the particular context unless it is a perfect and natural fit for that context.
- Translate the intended meaning of the colloquialism in the source text (as opposed to literally translating the original colloquialism in the source text), but only if the colloquialism's meaning is an integral part of the text that can't be omitted.
- If the colloquialism can be omitted without affecting the meaning of the text, omit it.

Literary Chinese offers a very large stock of idioms and allusions, which makes it tempting to use them everywhere. Use only idioms a general reader knows (check the Ministry of Education Dictionary of Chinese Idioms, 1.1), and no more than one per sentence.

**Samples of acceptable Literary Chinese colloquialisms**

- 小試牛刀 (to try one's hand; attested in Minecraft as an advancement title)
- 萬事俱備 (all ready to go)
- 一舉兩得 (to kill two birds with one stone; to attain two objectives or gain two advantages by a single move)
- 事半功倍 (to yield twice the result with half the effort) / 事倍功半 (to get half the result with twice the effort)
- 同心協力 (to pull together; to work together with one heart)
- 量體裁衣 (tailor-made; preferred over the modern 量身打造)
- 一目了然 (clear at a glance)

**Samples of unacceptable Literary Chinese colloquialisms (provide English explanation for all the terms)**

- Internet slang of any kind, e.g. 冏 (an emoticon-like character for embarrassment), 醬 (for 這樣, "like this"), 童鞋 (for 同學, "classmate"), 給力 ("awesome").
- Pseudo-classical internet memes, e.g. 吾輩 used jokingly for "I," 朕知道了 ("We, the emperor, have taken note"), 汝甚吊 ("you're so cool"). They read as parody.
- Obscure allusions (僻典) that need a commentary, e.g. 刻舟求劍 is fine, but 鼫鼠五技 ("the flying squirrel's five useless skills") is not, because most readers will not know it.
- Allusions with a negative or violent origin used in a positive sense, e.g. 破釜沉舟 ("break the cauldrons and sink the boats") for "commit to an upgrade."
- Wordplay that only works for some readers, e.g. homophone puns based on Mandarin pronunciation, unless the product is a game and the pun is the point.

#### 4.2.3 Modifiers

In Literary Chinese localized text, you often need to translate modifiers into different parts of speech, for example, modifiers can be translated as a meaning of verb, subjective complement, adverb, and etc, for better readability. Literary Chinese prefers verbs and short clauses to long noun phrases.

Example:

| English | Less fluent translation | Correction | Comment |
| --- | --- | --- | --- |
| Invalid value for the certificate validator type. | (-) 對憑證驗證程式類型之無效之值。 | (+) 憑證驗證程式類型之值無效。 | The meaning is "The value for the certificate validator type is invalid," which is more fluent. |
| Setup is optimizing your system for better performance. | (-) 安裝程式方最佳化系統，以獲更佳之效能。 | (+) 安裝程式方調校系統，以增其效。 | "better performance" is translated as a meaning of "to increase performance." |
| For more effective troubleshooting, use this error message. | (-) 為更有效之疑難排解，請用此錯誤訊息。 | (+) 欲排解疑難而有效，請用此錯誤訊息。 | "more effective troubleshooting" is translated as a meaning of "to troubleshoot effectively." |

Also pay special attention when it comes to translating relative clauses. In Chinese, the modified element always follows the modifier, no matter what kind of modifier it is and how long the modifier is. However, readers might get lost when the modifier is too long.

Literary Chinese has a dedicated tool for this: the ⋯⋯者 and 所⋯⋯ constructions, which turn a relative clause into a short noun phrase that can stand after the head noun (用此電腦者, "those who use this PC"; 所下載之檔, "the files that were downloaded").

With this in mind, avoid literal word-for-word translation or run-on sentences with stacked modifiers. The goal is to make the translated text sounds natural.

Example:

| English | Less fluent translation | Correction | Comment |
| --- | --- | --- | --- |
| The Chart Web Part is a Web Part that can be created and added to a SharePoint site to enable users to view performance and other types of information at a glance. | (-) 圖表網頁組件，可建立並增於 SharePoint 網站之網頁組件，使用者對於效能及他類資訊能一目了然。 | (+) 可立圖表網頁組件而增於 SharePoint 網站，使用者觀效能諸訊，一目了然。 | When translating strings that consist of relative clauses, do not simply use a comma to separate the modified and the modifier. |
| This document describes a number of the new features, and gives details about scenarios in which they may be useful. | (-) 本文件將描述一些新功能，並且詳細說明它們可能很有用之案例。 | (+) 本文述諸新功能，並詳其所宜用之境。 | Avoid word-for-word translation. |

#### 4.2.4 Nouns

In Literary Chinese, no specific considerations are given to nouns since there is no noun inflection and singular/plural are not distinguished. Plurality is shown, when it matters, with 諸 (諸檔, "the files"), 眾 (眾人), 群, or a number; the vernacular suffix 們 is never used. It is frequently omitted without affecting overall meaning and is also grammatically accepted.

Classical nouns can also act as verbs (名詞活用). This is natural in Literary Chinese, but in UI text use it only when the verb reading is the common one (e.g. 名之, "to name it"); otherwise use an explicit verb.

#### 4.2.5 Prepositions

Be aware of proper preposition use in translations. Many translators, influenced by the English language, omit them or change the word order.

In Rune's voice, use of prepositions is another way to help convey a casual or conversational tone. Starting or ending a sentence with a preposition is acceptable practice in conveying this voice.

Pay attention to the correct use of the preposition in translations. Based on the context, the same preposition should be translated differently. For example, "for" is not always 為; "on" is not always 上. The classical prepositions 於、以、自、與、為 cover most needs; avoid the vernacular 在、從、跟、把、對於.

Example:

| US Expression | Literary Chinese expression | Comment |
| --- | --- | --- |
| Storage Expansion Card for Xbox Series X\|S | Xbox Series X\|S 所用之擴充儲存卡 | In this case, "for" is translated with a 所用之 phrase. |
| For external users, please contact your system administrator. | 外部使用者，請詢系統管理員。 | In this case, "for" is not translated; the topic is fronted. |
| Save the file on the desktop. | 存檔於桌面。 | "on" is translated as 於, placed after the verb phrase. |
| Create modules from this template | 依此範本立模組 | "from" is translated as 依, not the vernacular 從 (從此範本建立模組). |

#### 4.2.6 Pronouns

In general, you do not have to translate every pronoun into Literary Chinese. As long as the meaning is not affected, omit the pronouns for fluent flow of the text. Omitting subjects and objects is the norm in Literary Chinese.

Use the following forms when a pronoun is needed:

| Person | Use | Avoid |
| --- | --- | --- |
| "you" (the user) | 君; 汝 in games; 諸君 (plural) | 你、您、爾、卿 |
| "we" (Rune, the product) | 吾等 | 我們、朕、本公司 (in UI) |
| "I" (the user speaking, e.g. "I agree") | 吾 / 余 | 我、在下、本人 |
| "it / they" (object) | 之 | 它、它們 |
| "its / their" (possessive) | 其 | 它的、他們的 |
| "this / these" | 此、是 | 這、這些 |

Example:

| English | Less fluent translation | Correction | Comment |
| --- | --- | --- | --- |
| Add a page to My Content on your My Site. | (-) 增一頁於君之「我的網站」上之「我的內容」。 | (+) 增一頁於「我的網站」之「我的內容」。 | Omit "your" for fluency. |
| This document describes a number of the new features, and gives details about scenarios in which they may be useful. | (-) 本文件述一些新功能，並詳說它們可能有用之案例。 | (+) 本文述諸新功能，並詳其所宜用之境。 | - Never use the vernacular non-human pronoun 它. If necessary, use 其 or 之. - For clarity, sometimes you may want to repeat the exact noun in place of the pronoun. |

#### 4.2.7 Punctuation

Classical texts were originally written without punctuation, or with only 句讀 marks (、 and 。, or circles and dots beside the characters) added by readers. **Do not reproduce this in functional text.** Unpunctuated or 句讀-only text is hard to scan and violates the "crisp and clear" principle. Use the modern full-width punctuation of Taiwan and Hong Kong, centered in the character cell, as defined in the Ministry of Education's Revised Handbook of Punctuation (1.1). This is also the practice of Classical Chinese Wikipedia and of the Minecraft translation (，。、：？！（）「」).

Unpunctuated or 句讀-only text may be used for purely decorative content (for example a splash screen, an inscription-style title, a quotation from a classical book presented as an image), never for instructions, errors or settings.

In Literary Chinese, there are two sets of conventions for localization of Software and Documentation.

Please refer to the following tables and use the correct set of punctuations.

For Software, the convention is as follows:

| Half-width | Full-width |
| --- | --- |
| [ ] (only in code-like strings, escapes and placeholders) | ， |
| ... (only for commands that open a dialog, and progress strings, see Ellipses) | 。 |
|  | 、 |
|  | ； |
|  | ： |
|  | ？ |
|  | ！ |
|  | （ ） |
|  | 「」『』 |
|  | 《》〈〉 |

For Documentation, the convention is as follows:

| Half-width | Full-width |
| --- | --- |
| [ ] (only in code-like strings) | ， |
|  | 。 |
|  | 、 |
|  | ； |
|  | ： |
|  | ？ |
|  | ！ |
|  | （ ） |
|  | 「」『』 |
|  | 《》〈〉 |
|  | ⋯⋯ |
|  | ． (間隔號) |

Note: Unlike Chinese (Traditional), Literary Chinese software text uses full-width colon, semicolon, question mark, exclamation mark and parentheses. This follows Minecraft practice (e.g. 舛物：「%s」; 上傳未成！（%s）; cited for the punctuation only: do not copy coinages such as 舛物 into general software) and keeps the text visually consistent, since a line of Literary Chinese rarely contains Latin text.

Detailed usage for some of these punctuations can be found in the following sections.

**Comma**

The full-width comma (，) is used in both software and document localization. Note comma is used when enumerating several items in English while pause symbol (、) is used in Literary Chinese.

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| This dialog box enables you to add constant input parameters, update input parameters, change the order of input parameters, and delete incorrect input parameters. | 此對話方塊可增常數輸入參數、更輸入參數、易其次第，及刪誤設之參數。 | Please note the pattern for this kind of sentence is ⋯⋯、⋯⋯、⋯⋯，及⋯⋯ |
| Content must be of type "empty", "eltOnly", "textOnly" or "mixed". | 內容之類必為 "empty", "eltOnly", "textOnly" 或 "mixed"。 | English commas are kept if most of the elements in a string are not localizable. For partial localized sentences, English punctuations should be used when the previous term and the coming term are unlocalized/English. Only punctuations next to Literary Chinese terms/wording should be full-width. In addition, in partial localized sentences, the full-width period (。) should be used. |

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| Microsoft, Windows, Outlook, PowerPoint, Azure, and Xbox Game Pass are either registered trademarks or trademarks of Microsoft Corporation in the United States and/or other countries. | Microsoft, Windows, Outlook, PowerPoint, Azure 及 Xbox Game Pass 者，Microsoft Corporation 於美國及/或他國/地區之註冊商標或商標也。 | Keep the English commas as is in this context. |

**Colon**

Use the full-width colon (：) in both software and documentation. Unlike Chinese (Traditional), do not use the half-width colon in UI, except inside code, paths and times (12:30).

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| Invalid argument: %1 | 引數無效：%1 | Software localization. |
| To activate the product, please follow these steps: | 欲啟用產品，請依下列諸步： | Document localization. |

**Dashes and hyphens**

Three different dash characters are used in English:

(1) Hyphen

The hyphen is used to divide words between syllables, to link parts of a compound word, and to connect the parts of an inverted or imperative verb form. It has no equivalent in Literary Chinese and is only kept inside English words, codes and dates written with Arabic digits.

(2) En Dash

The en dash ( – ) is used as a minus sign, usually with spaces before and after. In Literary Chinese, keep it as same as English.

The en dash is also used in number ranges, such as those specifying page numbers. No spaces are used around the en dash in this case. In Literary Chinese, please proceed as follows:

Example:

| English Text | Literary Chinese text | Comment |
| --- | --- | --- |
| 500–1000 | 500–1000 | When the strings contain only numbers, keep it as is. Mostly seen in software localization. |
| Persistence performance has increased by a factor of 2.5 – 3.0. | 持續之效，增二倍半至三倍。 | Depending on the context, you may want to use 至 in place of en dash for better flow of the text. In running text, numbers may also be written in Chinese numerals (see Numbers in 4.2.11). |

(3) Em Dash

The em dash (—) is used to emphasize an isolated element or introduce an element that is not essential to the meaning conveyed by the sentence. In Literary Chinese, it should not be used as it looks the same as the character for "one" (一). Oftentimes, there is no need for such punctuation through rephrasing; Literary Chinese can mark an aside with a ⋯⋯者 phrase or a separate sentence. If punctuation is needed, you may want to use （ ）, ： or a comma to emphasize the element.

**Ellipses (Suspension points)**

In documentation, use the ellipsis of six centered dots over two character spaces, the form given in the Revised Handbook of Punctuation and in W3C clreq. Encode it as ⋯⋯ (two U+22EF MIDLINE HORIZONTAL ELLIPSIS), which Unicode recommends for Chinese and which stays centered whatever the font; clreq notes that two U+2026 (⋯⋯) is also common, but use only one form in a product. In software, the half-width "..." may be kept on commands that open a dialog and on progress strings, for consistency with the platform; Minecraft uses both "..." and "⋯" (協器置設⋯; the coinage itself is not a model for general software), so be consistent within a product.

Keep in mind the following when using ellipses/suspension points:

- If a UI containing ellipses appears in a descriptive string or procedural steps, you could omit ellipses.

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| Click "About..." for more information. | 欲詳，請擇「關於」。 | "About..." is a UI. When it is enclosed in 「」, ellipses should be omitted. |

**Period**

The full-width period (。) is used in both software and document localization.

Adhere to the following guidelines when determining whether to include a period at the end of a list or table entry:

- When a full sentence is followed by text enclosed in parentheses, remove the period before the opening parenthesis.

Example:

| English Text | Literary Chinese Text | Comment |
| --- | --- | --- |
| Wizard mode. (Default if no other parameters are specified.) | 精靈式（未指他參數則為預設）。 | Please pay attention to the position of the period. |

- Buttons, menu items, titles and short labels take no period (畢, 存, 生界之名).
- A sentence ending in a final particle (也、矣、乎、哉) still takes 。, ？ or ！ after the particle.

If your translation is longer than the English text, or if you split your translation into several independent sentences, use common sense and insert a period if it improves readability.

**Quotation marks**

Quotation marks are used when referring to Literary Chinese.

In US source strings, you may find software references surrounded by English quotation marks.

English quotation marks are used when referring to UI entries, properties, reserved words, parameters, titles of manuals, chapters and sections, quoted passage, etc.

In Literary Chinese, follow the rules as follows:

- UI: In US source strings, you may find software references surrounded by English quotation marks. In Literary Chinese, UI should be enclosed with 「」.

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| Click "About" for more information. | 欲詳，請擇「關於」。 | Corner brackets are used instead of English quotation marks when referring to UI terms in software strings. |

- Properties, reserved words, parameters: Keep the quotation marks as English. No need to enclose these items with 「」.

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| Content must be of type "empty", "eltOnly", "textOnly" or "mixed". | 內容之類必為 "empty", "eltOnly", "textOnly" 或 "mixed"。 | Some of these items look the same as the localizable ones. When in doubt, consult English Online Help for the product. |

- Titles of user guides, chapters and sections: Use 《》 for books, manuals, etc. Use 〈〉 for chapters and sections. Separate a book and its chapter with the 間隔號 inside one pair of marks if both are named together (《禮記．禮運》).

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| ... see Chapter 12 in the Microsoft Word for Windows User's Guide. | ⋯⋯請閱《Microsoft Word for Windows 使用者指南》第十二章。 | 《》 for books, guides... |
| ... see "Special Characters" in chapter 4, "Programming Fundamentals." | ⋯⋯請閱第四章〈程式寫作基礎〉之〈特殊字元〉一節。 | 〈〉 for chapters and sections... |

Note: Chinese (Traditional) uses ＜＞ (full-width less-than and greater-than signs) for chapters. Literary Chinese uses the proper angle brackets 〈〉 (U+3008, U+3009), as the Revised Handbook of Punctuation and Classical Chinese Wikipedia do.

- Quoted passage, new terms and emphasis: Use 「」 for these scenarios. Use 『』 for a quotation inside a quotation.

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| ... look on the World Wide Web. The World Wide Web is... | ⋯⋯覽於「全球資訊網」。全球資訊網者⋯⋯ | Used for new terms or words that are capitalized to catch readers' attention. |
| See the "Troubleshooting 'Setup'" chapter. | 請閱〈排解「安裝」之疑難〉一章。 | 「」 inside 〈〉; 『』 inside 「」. |

- Proper-name mark (專名號) and wavy book-title mark (書名號甲式): these underline marks are used in printed editions of classical texts, but they cannot be reliably displayed in software strings. Do not use them; use 《》〈〉 for titles and nothing for proper names.

**Parentheses**

Full-width parentheses （ ） are used in both software and document localization, except around Latin-only text inside code-like strings, where half-width ( ) may be kept.

There is no space between the parentheses and the text inside them.

Literary Chinese prose traditionally avoids parentheses; Classical Chinese Wikipedia asks editors to avoid them where possible. Prefer to rephrase, and keep parentheses for acronyms (4.1.2), placeholders and short notes.

#### 4.2.8 Sentence fragments

In Rune's voice, use of sentence fragments helps convey a conversational tone. They are used whenever possible as they are short and to the point.

For Literary Chinese, sentence fragments can also be used to convey a friendly and natural tone, making translation short and straight to the point. Literary Chinese is especially suited to fragments: a verb and its object, or a topic and a comment, can stand alone.

| English source text | Literary Chinese long form | Literary Chinese sentence fragment |
| --- | --- | --- |
| Use the following steps. | 請依下列之諸步驟而行。 | 其步如下： |
| Please refer to the diagram | 請參考下方之圖 | 如圖 |
| If you want to continue, please click... | 若君欲繼續，請擇⋯⋯ | 欲續，請擇⋯⋯ |

Note: Use 如下 ("as below"), not the classical 如左 ("as on the left"), because 如左 assumes vertical, right-to-left layout.

#### 4.2.9 Singular and plural

If a generic English word is to be kept untranslated, please remove the plural "s" and capitalize the first letter of the word.

Example:

| English text | Literary Chinese text | Comment |
| --- | --- | --- |
| Select one or more cookies | 擇一或數 Cookie | Remove the plural "s" and capitalize the first letter of the word. |

#### 4.2.10 Spacing

Spacing is an important consideration when localizing the strings into Literary Chinese.

The following general rules are applied:

- Half-width space needed between Han characters and English letters or Arabic numbers.

Example:

| English | Translated text | Comment |
| --- | --- | --- |
| Serializers could not deal with unknown xsi:type information. | Incorrect: 序列化程式不能處未明之xsi:type訊。 Correct: 序列化程式不能處未明之 xsi:type 訊。 | Space needed between Han characters and English letters |
| March 14, 2021 | 2021 年 3 月 14 日 | Space needed between Han characters and Arabic digits. When the date is written in Chinese numerals (二〇二一年三月十四日), no space is used. |

Note: Minecraft writes physical key names without a space (擊Enter以啟復辭). Follow the product's existing practice for strings that are already established; use the space in new content.

- No space between Han characters and a string placeholder (%s, %1$s, {0}), because the replacement may be Chinese text. Example: 生界%s, 尋元「%2$s」於類「%1$s」未成 (Minecraft).
- A numeric placeholder (%d, %u, %ld) is always replaced by Arabic digits, so put a half-width space on both sides, as for digits. Example: 在線者 %d 人.
- Half-width space needed between Han characters and half-width punctuation that remains in the text, such as half-width ( ) or [ ] around Latin-only text.

Example:

| English | Translated text |
| --- | --- |
| If you are using a third party (non-Windows) firewall, or a Windows Firewall that is subject to domain policy, you must manually configure the firewall for the caching features to work properly. | Incorrect: 若用他方（非Windows）防火牆，或 Windows 防火牆受制於網域原則，則須手設防火牆，快取乃得正常運作。 Correct: 若用他方（非 Windows）防火牆，或 Windows 防火牆受制於網域原則，則須手設防火牆，快取乃得正常運作。 |
| Right-click the RFID process. | Incorrect: 以右鍵擊「RFID處理程序」。 Correct: 以右鍵擊「RFID 處理程序」。 |

- No space needed around full-width punctuation marks.

Example:

| English | Translated text | Comment |
| --- | --- | --- |
| To identify yourself, please enter your extension or full phone number followed by pound (#). | 欲明身分，請輸分機或全號，而後按井字鍵（#）。 | No space needed between Han characters and full-width punctuation. |
| The BTSLIBinterop.jar file is generated by the EnterpriseOne system by following the instructions included in the Installation Guide for the adapters. | BTSLIBinterop.jar 檔者，EnterpriseOne 系統依配接器《安裝指南》所載之指示而生。 | No space needed between Han characters and full-width punctuation. |

#### 4.2.11 Syntax

Syntax and register differ between Literary Chinese and English (and between Literary Chinese and Modern Chinese) in the following ways:

**Difference #1** Passive voice is used very frequently in English sentences. In Literary Chinese, the passive (見、為⋯⋯所、於) is possible but much rarer, and the vernacular 被 is never used. If the translated text contains many passive sentences, it does not sound natural and compromises the overall readability. Please rephrase the source in the active voice, or simply omit the agent.

Example:

| English | Less fluent translation | Correction | Comment |
| --- | --- | --- | --- |
| The Chart Web Part is a Web Part that can be created and added to a SharePoint site to enable users to view performance and other types of information at a glance. | (-) 圖表網頁組件可被建立並被增於 SharePoint 網站，使用者對效能及他類資訊能一目了然。 | (+) 可立圖表網頁組件而增於 SharePoint 網站，使用者觀效能諸訊，一目了然。 | Rephrase in the active voice. |
| The file is saved automatically. | (-) 檔案被自動儲存。 | (+) 檔將自存。 / (+) 系統自存其檔。 | Classical Chinese uses the "notional passive" (意念被動): the object as subject, with no passive marker. Name the agent when it matters. |
| A work item, also called a task, is an activity that is assigned to and must be executed by an actor. | 工作項目，亦被稱為工作，是一個被指派給執行者之活動且必須被執行者執行。 | 工作項目，亦謂之工作，乃授於執行者而必由其行之事也。 | Use 謂之 for "is called," and the ⋯⋯者⋯⋯也 / 乃 pattern for definitions. |

**Difference #2** Word order. Keep the classical word order in the few constructions where it differs from Modern Chinese, but only where the result is common and easily understood:

- Pronoun object before the verb in negative sentences: 未之有也 (not 未有之也); 莫之能禦.
- A bare interrogative pronoun object goes before the verb: 何為？ 何以？ (not 為何？ 以何？). A noun phrase modified by 何 may follow the verb (為何事？ is fine).
- Prepositional phrases with 於 usually follow the verb: 存檔於桌面 (not 於桌面存檔).

**Difference #3** Questions and confirmation prompts. Use a final particle rather than the vernacular 嗎/呢/是否要:

| English | Avoid | Use |
| --- | --- | --- |
| Do you want to save changes to %1? | 是否要儲存對 %1 所做之變更？ | 存%1之所易乎？ |
| Are you sure you want to delete this world? | 確定要刪除此生界嗎？ | 必欲刪此生界乎？ |
| Continue? | 繼續嗎？ | 續乎？ |

Minecraft uses the same patterns: 必欲行諸？ ("are you sure you want to do it?"), 確行之？, 下傳而設之乎？.

**Difference #4** Negation. Choose the negative by meaning: 不 (simple negation), 未 (not yet; "has not happened"), 無 (there is no), 非 (is not), 勿/毋 (don't, imperative), 弗 (not, before a transitive verb whose object is left out, roughly 不之; Minecraft: 弗許). When the object is stated, use 不 (不能刪此檔, not 弗刪此檔). 未 is the right choice for most "failed / not found yet" messages (尋⋯⋯未得; 上傳未成).

**Numbers**

- In running text, write numbers in Chinese numerals: 三十、四、二倍半 (Minecraft: 去三十方而中鵠心; 以四陶片合爲飾甕).
- Use Arabic numerals for measurements with units of measure where precision matters (1 TB, 1080p), version numbers, dates and times generated by the system, codes, data, tables, and any number that comes from a placeholder (%d).
- Do not mix the two systems in one number (三.5 is wrong).
- Count nouns with the classical order "number + noun" (三檔, 五項) or "noun + number + measure word" (檔三份, 人三名). The vernacular "number + measure word + noun" (三個檔案) is acceptable only when the other orders are unclear. Never use the general measure word 個 if it can be avoided.
- Dates: use the Gregorian calendar with 年、月、日 (2026 年 12 月 11 日, or 二〇二六年十二月十一日 in prose). Do not convert to era names (年號) or the sexagenary cycle (干支), except in decorative content. The MediaWiki `lzh` localization formats dates as Y年n月j日 with the weekday in parentheses, and shows Han-decimal digits by default; this is acceptable where the platform does it consistently.
- Times: 24-hour format with Arabic digits (14:30), or 午前/午後 with the 12-hour format (see 4.1.2).

#### 4.2.12 Verbs

In Rune's US English source voice, verb tense helps to convey clarity. Simple tenses are used. The easiest tense to understand is the simple present, like we use in this guide. Avoid future tense unless you are describing something that will really happen in the future and the simple present tense is inapplicable. Use simple past tense when you describe events that have already happened.

Literary Chinese has no tense. Express time and aspect with adverbs and particles only when needed: 已/既 (already), 矣 (new situation, completed), 將 (will), 方/正 (in progress), 嘗 (have once). Do not add them to every verb.

Continuous operations are usually expressed in English with a gerund, which should be translated into Literary Chinese with the pattern 方⋯⋯ (or 正⋯⋯). This is also Minecraft practice (方下傳, 方備汝之生界, 方上傳「%s」).

Example:

| English | Preferred translation | Please avoid... | Comment |
| --- | --- | --- | --- |
| Saving text file… | (+) 方存文字檔⋯ | (-) 儲存文字檔案中⋯ / (-) 正在儲存文字檔案⋯ | 中 and 正在 are vernacular. |
| Completing installation… | (+) 方畢安裝⋯ | (-) 完成安裝中⋯ | |
| Downloading | (+) 方下傳 | (-) 下載中 | Attested in Minecraft. |

In English, the titles for chapters usually begin with phrases such as "Working with …" or "Using …" Do not apply the pattern 方… as these titles have nothing to do with continuous operations. A noun phrase with 之法 or 用法 often makes a better title.

Example:

| English | Correct translation | Incorrect translation |
| --- | --- | --- |
| Using Paint | (+) 小畫家用法 / (+) 用小畫家 | (-) 方用小畫家 |
| Selecting and editing objects | (+) 擇物與編物 | (-) 方擇及編物件 |

## 5 Localization considerations

Localization means that the translated text needs to be adapted to the local language, customs and standards.

The language in Rune should have the "look and feel" of software originally written in Literary Chinese, using idiomatic syntax and terminology, while at the same time maintaining a high level of terminological consistency, so as to guarantee the maximum user experience and usability for our customers.

For Literary Chinese, "originally written in Literary Chinese" means text a cultivated reader would accept as real 文言, not Modern Chinese with 之 and 也 added. At the same time, the product is modern software, and its modern concepts keep their established modern names (see 2.1.2).

### 5.1 Accessibility

Accessibility options and programs are designed to make the computer usable by people with cognitive, hearing, physical, or visual disabilities.

Hardware and software components engage a flexible, customizable user interface, alternative input and output methods, and greater exposure of screen elements. Some accessible products and services may not be available for Literary Chinese. In particular, no text-to-speech voice is designed for Literary Chinese; screen readers will read it with a Mandarin (zh-TW or zh-CN) voice, which may mispronounce characters with literary readings. Double-check with the appropriate resources.

General accessibility information can be found at https://www.microsoft.com/en-us/accessibility/.

### 5.2 Applications, products, and features

Application/product names are often trademarked or may be trademarked in the future and are therefore rarely translated. Occasionally, feature names are trademarked, too (e.g. IntelliSense™).

Sometimes product names can be confused with general component names. For example, "Microsoft Transaction Server," "Microsoft Message Queue" and "Microsoft Distributed Transaction Coordinator" are product names so they should be left in English. During localization process, you may encounter "transaction server (異動伺服器)," "message queue (訊息佇列)," which are not specific product names but just general component names so they should be translated. You can distinguish them whether "Microsoft" is preceded or not, or sometimes based on the context.

Product names are also often confused with applets or built-in component names. For example, "Microsoft Notepad (Microsoft 記事本)" is not a separate product but one of the built-in components in Windows. So it can be localized. Use the approved Chinese (Traditional) name of a built-in component unless the project glossary gives a Literary Chinese name.

Game titles follow the same rule. The name of the game stays as approved by the publisher (for example, the Minecraft 文言 translation calls the game 礦藝 in translatable strings such as 恭迎至礦藝！; never use such a name in trademark notices).

There are some cases where product names are translated in unavoidable circumstances. Such examples are packages, marketing materials and press releases.

**Version numbers**

Version numbers always contain a period (e.g. Version 4.2). Note the following punctuation examples of "Version x.x":

| US English | Literary Chinese target |
| --- | --- |
| Version 4.2 | 4.2 版 |
| Version 1.17.1 | 1.17.1 版 |

Version numbers are usually also a part of version strings, but technically they are not the same. Never write version numbers in Chinese numerals.

**Translation of version strings**

Product, feature and component names are often located in the so-called "version strings" as they appear in the software.

Version strings that contain copyright information should always be translated.

Example:

| US English | Literary Chinese target |
| --- | --- |
| © 2022 Microsoft Corporation. All rights reserved. | © 2022 Microsoft Corporation。版權所有。 Keep "Microsoft Corporation" in English; "All rights reserved" is 版權所有 (the established legal phrase, also correct Literary Chinese). |

### 5.3 Trademarks

Trademarked names (including Rune and third-party trademarks such as Microsoft) shouldn't be localized unless local laws require translation and an approved translated form of the trademark is available. A list of Microsoft trademarks is available for your reference at the following location: https://www.microsoft.com/en-us/legal/intellectualproperty/Trademarks/

### 5.4 Localization rules for special URLs

- If the URL is embedded in the text and the destination page is already localized, then the translation must be consistent with that on the actual page.
- If the URL is embedded in the text and the destination page is not localized yet, please translate the link text and add （英文） at the end of the text so the users know they are going to be directed to an unlocalized website. If the destination page is available in Chinese (Traditional), link to it and add （白話）.

Note: （英文） and （白話） do not refer to the original English text. These characters must be added as is to let the users know which language the website is in.

- If the URL is not embedded in the text but explicitly mentioned the download location or URL destination: the translation must be consistent with that on the actual page if the page is already localized.
- If the URL is not embedded in the text but explicitly mentioned the download location or URL destination: please translate the link text and add （英文） at the end of the text if the page is not localized yet, so the users know they are going to be directed to an unlocalized website.

Example:

Source: The Windows reference document titled "User Guide," which is available for download at http://www.microsoft.com
Translation: Windows 參考文書〈使用者指南〉（英文），可於 http://www.microsoft.com 下傳。

- If the URL leads to an article that is machine-translated: instead of using the machine translate title, please translate the link text on your own and add （機譯） at the end of the text, so the users know they are going to be directed to a machine-translated page.

### 5.5 Reference materials without translations

During translation, you might come across some reference book titles in the appendix, here are some guidelines for you to follow.

**Localization rules for special reference materials**

- For books that are not translated into Chinese, please keep the title in English.

Source: This article contains comments, corrections, and information in "Introducing Software Localization in Microsoft".
Translation: 此文載 "Introducing Software Localization in Microsoft" 一書之註解、訂正與資訊。

- For chapters and sections that are not translated in the book, please keep them in English.

Source: For information, view the "Industry Today" in "Introducing Software Localization in Microsoft".
Translation: 欲詳，請閱 "Introducing Software Localization in Microsoft" 中 "Industry Today" 一節。

- For books and classical texts that exist in Chinese, use the established Chinese title in 《》 (e.g. 《論語》, 《天演論》).

- If a passage is excerpted from a book that is not translated, please keep the original text and add your own translation in parentheses.

Source: Terminology management is the key to the success of the project. We need to start to collect the terminologies as early as possible in order to keep the content consistent.
Translation: Terminology management is the key to the success of the project. We need to start to collect the terminologies as early as possible in order to keep the content consistent.（詞彙之理，專案成敗之所繫也。宜早集詞彙，以一其內容。）

### 5.6 Software considerations

This section refers to all menus, menu items, commands, buttons, check boxes, etc., which should be consistently translated in the localized product.

#### 5.6.1 Arrow keys

The arrow keys move input focus among the controls within a group. Pressing the right arrow key moves input focus to the next control in tab order, whereas pressing the left arrow moves input focus to the previous control. Home, End, Up, and Down also have their expected behavior within a group. Users can't navigate out of a control group using arrow keys.

#### 5.6.2 Error messages

Error messages are messages sent by the system or a program, informing the user of an error that must be corrected in order for the program to keep running. The messages can prompt the user to take action or inform the user of an error that requires rebooting the computer.

Considering the underlying principles of Rune's voice, translators are encouraged to apply them to ensure target translation is more natural, empathetic and not robot-like. In Literary Chinese, an error message should be short, calm and polite: state what happened, then what to do (遇謬，請於後試之。 — Minecraft).

In the US product you can often find messages that are phrased differently even though they have the same meaning. Try to avoid this in the localized Literary Chinese version. Use one standard translation as in the examples below:

| English term | Correct Literary Chinese translation |
| --- | --- |
| Press F1 to get Help / If you want Help press F1 / To get Help press F1 | 按 F1 以求助 |
| Not enough memory / Insufficient memory / There is not enough memory | 記憶體不足 |
| Save changes to %1? / Do you want to save changes to %1? | 存%1之所易乎？ |

**Literary Chinese style in error messages**

It is important to use consistent terminology and language style in the localized error messages, and not just translate them as they appear in the US product.

**Standard phrases in error messages**

When translating standard phrases, standardize. Note that sometimes the US uses different forms to express the same thing.

The phrases below commonly occur in error messages. When you are translating them, try to use the provided target phrases. However, feel free to use other ways to express the source meaning if they work better in the context.

Examples:

| English | Translation | Example | Comment |
| --- | --- | --- | --- |
| Cannot … / Could not … | 不能⋯⋯ / 無以⋯⋯ | Source: Cannot delete the file. Target: 不能刪此檔。 | Use 無以 when the reason is a missing precondition: 不得所下載之檔，無以製可開機之 USB 隨身碟。 |
| Failed to … / Failure of … | ⋯⋯未成 | Source: Failed to delete the file. Target: 刪檔未成。 | Recommended translation; attested in Minecraft (上傳未成！). |
| Cannot find … / Could not find … / Unable to find … / Unable to locate … | 未得⋯⋯ / 尋⋯⋯未得 | Source: Unable to locate data source. Target: 未得資料來源。 | n/a |
| Not enough memory / Insufficient memory / There is not enough memory / There is not enough memory available | 記憶體不足 | Source: There is not enough memory available to perform the operation. Target: 記憶體不足，不能行此事。 | If another phrase is attached to this type of strings, use 不能 + Verb. |
| ... is not available / ... is unavailable | ⋯⋯不可用 | Source: Internet access is not available. Target: 網際網路不可用。 | If the subject is a person, then this might be 不在, 未上線 or 無暇, depending on the context. |
| You might want to... / You may want to.... | 宜⋯⋯ | Source: You might want to use the latest version. Target: 宜用最新之版。 | Please avoid 君或欲⋯⋯ ("you might wish to"), which is a calque. |
| Invalid … | ⋯⋯無效 | Source: Invalid session. Target: 會話無效。 | Same pattern as Minecraft's 無效ID. |
| Something went wrong. Try again later. | 遇謬，請於後試之。 | n/a | Attested in Minecraft. |

**Error messages containing placeholders**

When localizing error messages containing placeholders, try to find out what will replace the placeholder. This is necessary for the sentence to be grammatically correct when the placeholder is replaced with a word or phrase. Note that the letters used in placeholders convey a specific meaning, see examples below:

%d, %ld, %u, and %lu means &lt;number&gt;
%c means &lt;letter&gt;
%s means &lt;string&gt;

Examples of error messages containing placeholders:

"Checking Web %1!d! of %2!d!" means "Checking Web &lt;number&gt; of &lt;number&gt;."
"INI file "%1!-.200s!" section" means "INI file "&lt;string&gt;" section."

In Literary Chinese, note that:

1. A number from a placeholder is always rendered in Arabic digits, so place it where a digit reads naturally. The clearest pattern is "noun + number (+ measure word)," or a ⋯⋯者 phrase followed by the number:

For example:

| Source | Translation | Notes |
| --- | --- | --- |
| %d users are online. | 在線者 %d 人。 | Use the ⋯⋯者 + number + measure word pattern; add the appropriate measure word (人、檔、項) according to the noun. |
| %d days left | 餘 %d 日 | Use 餘 (remaining), not 余 ("I"). |

2. No space is needed if the placeholder is to be replaced with a localized string.

For example:

| Source | Translation | Notes |
| --- | --- | --- |
| Click the Finish button to exit the [Wizard]. | 擇「畢」以出[Wizard]。 | [Wizard] will be replaced with a localized name. Therefore, there is no need to keep a space between 出 and [Wizard]. |

3. Check that the particle at the end of the sentence still fits whatever the placeholder may contain. Do not put a placeholder directly before 也 or 矣 if the replaced text may end in punctuation.

#### 5.6.3 Keyboard shortcuts

Sometimes, there are underlined or highlighted letters in menu options, commands or dialog boxes. These letters refer to keyboard shortcuts, which help the user to perform tasks more quickly. For example, the following menu options:

<u>N</u>ew

<u>C</u>ancel

<u>O</u>ptions

| Keyboard shortcuts special options | Usage: Is it allowed? | Notes |
| --- | --- | --- |
| "Slim characters," such as I, l, t, r, f can be used as keyboard shortcuts | yes | Always convert the lowercase letter to the uppercase one. Example: Source: E&xit Target: 退(&X) |
| Characters with downstrokes, such as g, j, y, p and q can be used as keyboard shortcuts | yes | Always convert the lowercase letter to the uppercase one. Example: Source: Re&play Target: 重播(&P) |
| Extended characters can be used as keyboard shortcuts | n/a | n/a |
| An additional letter, appearing between brackets after item name, can be used as keyboard shortcuts | yes | n/a |
| A number, appearing between brackets after item name, can be used as keyboard shortcut | yes | n/a |
| A punctuation sign, appearing between brackets after item name, can be used as keyboard shortcut | yes | n/a |
| Duplicate keyboard shortcuts are allowed when no other character is available | no | n/a |
| No keyboard shortcut is assigned when no more characters are available (minor options only) | n/a | n/a |

Content writers usually just refer to "keyboard shortcuts" in content for a general audience. In localization, however, we distinguish the following terms:

| Term | Usage |
| --- | --- |
| access key | A subtype of keyboard shortcut. A letter or number that the user types to access UI controls that have text labels. Access keys are assigned to top-level controls so that the user can use the keyboard to move through the UI quickly. Example: F in Alt+F. Example in UI localization: H&ome. In keyboard shortcuts, most access keys are used with the Alt key. |
| key tip | The letter or number that appears in the ribbon when the Alt key is pressed. In UI localization, the key tip is the last character present in the strings after the "\`" character. Example: In UI localization Home\`H |
| shortcut key | A subtype of keyboard shortcut. A key that the user types to perform a common action without having to go through the UI. Shortcut keys are not available for every command. Example: Ctrl+N, Ctrl+V. In keyboard shortcuts, most shortcut keys are used with the Ctrl key. Ctrl+letter combinations and function keys (F1 through F12) are usually the best choices for shortcut keys. |

For Literary Chinese, the convention of translating strings with keyboard shortcuts is

"translated text(KeyboardShortcut symbolCapitalized latin key character)"

No space is needed between the translated text and ( ). The parentheses around the access key are half-width, as in Chinese (Traditional), because they are part of the control's label syntax.

Examples:

| Source | Correct example | Incorrect example |
| --- | --- | --- |
| E&xit | 退(&X) | 退(X) |
| &Print | 印(&P) | 印(&p) |
| Re&play | 重播(&P) | 重播 (&P) |
| Capture object &1 | 擷物一(&1) | 擷物 1(&1) |
| &MIME | MIME(&M) | MIME |
| &amp;About | 關於(&amp;A) | 關於(&A) |
| Show _More Buttons | 示餘鈕(_M) | 示餘鈕(&M) |
| Home\`H | 常用\`H | 常用(&H) |
| Co&ndition\`O | 條件(&N)\`O | 條件(&N)O |
| &Preview in Multiple Browsers (800 x 600) | 以眾瀏覽器預覽 (800 x 600)(&P) | 以眾瀏覽器預覽(&P)(800 x 600) |

However, there are some other scenarios to be noticed:

1. If a string is followed by "!" or "?", put the keyboard shortcut behind them.

Examples:

| Source | Correct example | Incorrect example |
| --- | --- | --- |
| &Start! | 始！(&S) | 始(&S)！ |
| &Stop? | 止乎？(&S) | 止(&S)乎？ |

2. If a string is followed by ":", ">" or "...", put the keyboard shortcut before them.

Examples:

| Source | Correct example | Incorrect example |
| --- | --- | --- |
| &Search: | 尋(&S)： | 尋：(&S) |
| Ne&xt > | 次(&X)> | 次>(&X) |
| A&bout... | 關於(&B)... | 關於...(&B) |
| Hyperl&ink...\`H | 超連結(&I)...\`H | 超連結(&I)\`H... |

3. If a full sentence ends with a period, put the keyboard shortcut after the period.

But if a sentence is long, it is also acceptable to delete the period and add the keyboard shortcut directly.

For example, 長句也。(&W) or 長句也(&W)

4. On rare occasions, a source string could only consist of numbers, a single letter or a punctuation mark. In this case, please keep it as is.

Examples:

| Source | Correct example | Incorrect example |
| --- | --- | --- |
| 1 | 1 | 1(&1) |
| 100% | 100% | 100% (&1) |
| 800 x 600 | 800 x 600 | 800 x 600 (&8) |
| S | S | S(&S) |
| ... | ... | …(&.) |

#### 5.6.4 Keys

In English, references to key names, like arrow keys, function keys and numeric keys, appear in normal text (not in small caps).

Literary Chinese follows Chinese (Traditional) key names: keep the name printed on the keycap in English, and translate only keys whose keycap shows a symbol or no text.

**Key names**

| English key name | Literary Chinese key name |
| --- | --- |
| Alt | Alt |
| Backspace | 退格鍵 |
| Break | Break |
| Caps Lock | Caps Lock |
| Ctrl | Ctrl |
| Delete | Delete |
| Down Arrow | 下向鍵 |
| End | End |
| Enter | Enter |
| Esc | Esc |
| Home | Home |
| Insert | Insert |
| Left Arrow | 左向鍵 |
| Num Lock | Num Lock |
| Page Down | Page Down |
| Page Up | Page Up |
| Pause | Pause |
| Right Arrow | 右向鍵 |
| Scroll Lock | Scroll Lock |
| Shift | Shift |
| Spacebar | 空格鍵 |
| Tab | Tab |
| Up Arrow | 上向鍵 |
| Windows key | Windows 鍵 |
| print screen | PRTSC SYSRQ |
| menu key | 功能表鍵 |

Note: Use 左向鍵/右向鍵 rather than 左鍵/右鍵, which mean the left/right mouse buttons (滑鼠左鍵/右鍵).

#### 5.6.5 Numeric keypad

It is recommended that you avoid distinguishing numeric keypad keys from the other keys, unless it is required by a given application. If it is not obvious which keys need to be pressed, provide necessary explanations.

#### 5.6.6 Shortcut keys

Shortcut keys are keystrokes or combinations of keystrokes used to perform defined functions in a software application. Shortcut keys replace menu commands and are sometimes given next to the command they represent. While access keys can be used only when available on the screen, shortcut keys can be used even when they are not accessible on the screen.

**Standard shortcut keys**

The Literary Chinese commands below are recommended forms for products that use a Literary Chinese UI. Where the product glossary has a different approved term, use the glossary. For Copy, use 謄 ("to copy out"): 複 alone means "double, repeated" and is easily confused with 復原; 複製 is acceptable where a two-character term is clearer.

| US command | US English shortcut key | Literary Chinese command | Literary Chinese shortcut key |
| --- | --- | --- | --- |
| **General Windows shortcut keys** | | | |
| Help window | F1 | 助覽之窗 | F1 |
| Context-sensitive Help | Shift+F1 | 隨境之助 | Shift+F1 |
| Display pop-up menu | Shift+F10 | 示快顯選單 | Shift+F10 |
| Cancel | Esc | 取消 | Esc |
| Activate\Deactivate menu bar mode | F10 | 啟/停選單列 | F10 |
| Switch to the next primary application | Alt+Tab | 轉至次一主程式 | Alt+Tab |
| Display next window | Alt+Esc | 示次一窗 | Alt+Esc |
| Display pop-up menu for the window | Alt+Spacebar | 示此窗之快顯選單 | Alt+空格鍵 |
| Display pop-up menu for the active child window | Alt+- | 示今子窗之快顯選單 | Alt+- |
| Display property sheet for current selection | Alt+Enter | 示所擇之屬性 | Alt+Enter |
| Close active application window | Alt+F4 | 闔今程式之窗 | Alt+F4 |
| Switch to next window within (modeless-compliant) application | Alt+F6 | 轉至程式內次一窗 | Alt+F6 |
| Capture active window image to the Clipboard | Alt+Prnt Scrn | 擷今窗之像至剪貼簿 | Alt+Prnt Scrn |
| Capture desktop image to the Clipboard | Prnt Scrn | 擷桌面之像至剪貼簿 | Prnt Scrn |
| Access Start button in taskbar | Ctrl+Esc | 啟工作列之「開始」 | Ctrl+Esc |
| Display next child window | Ctrl+F6 | 示次一子窗 | Ctrl+F6 |
| Display next tabbed pane | Ctrl+Tab | 示次一頁籤 | Ctrl+Tab |
| Launch Task Manager and system initialization | Ctrl+Shift+Esc | 啟工作管理員 | Ctrl+Shift+Esc |
| **File menu** | | | |
| File New | Ctrl+N | 檔 > 新立 | Ctrl+N |
| File Open | Ctrl+O | 檔 > 開 | Ctrl+O |
| File Close | Ctrl+F4 | 檔 > 闔 | Ctrl+F4 |
| File Save | Ctrl+S | 檔 > 存 | Ctrl+S |
| File Save as | F12 | 檔 > 另存 | F12 |
| File Print Preview | Ctrl+F2 | 檔 > 印前覽 | Ctrl+F2 |
| File Print | Ctrl+P | 檔 > 印 | Ctrl+P |
| File Exit | Alt+F4 | 檔 > 退 | Alt+F4 |
| **Edit menu** | | | |
| Edit Undo | Ctrl+Z | 編 > 復原 | Ctrl+Z |
| Edit Repeat | Ctrl+Y | 編 > 重行 | Ctrl+Y |
| Edit Cut | Ctrl+X | 編 > 剪 | Ctrl+X |
| Edit Copy | Ctrl+C | 編 > 謄 | Ctrl+C |
| Edit Paste | Ctrl+V | 編 > 貼 | Ctrl+V |
| Edit Delete | Ctrl+Backspace | 編 > 刪 | Ctrl+退格鍵 |
| Edit Select All | Ctrl+A | 編 > 全擇 | Ctrl+A |
| Edit Find | Ctrl+F | 編 > 尋 | Ctrl+F |
| Edit Replace | Ctrl+H | 編 > 代 | Ctrl+H |
| Edit Go To | Ctrl+G | 編 > 往 | Ctrl+G |
| **Help menu** | | | |
| Help | F1 | 助 | F1 |
| **Font format** | | | |
| Italic | Ctrl+I | 斜 | Ctrl+I |
| Bold | Ctrl+B | 粗 | Ctrl+B |
| Underlined\Word underline | Ctrl+U | 底線 | Ctrl+U |
| Large caps | Ctrl+Shift+A | 大寫 | Ctrl+Shift+A |
| Small caps | Ctrl+Shift+K | 小型大寫 | Ctrl+Shift+K |
| **Paragraph format** | | | |
| Centered | Ctrl+E | 居中 | Ctrl+E |
| Left aligned | Ctrl+L | 靠左 | Ctrl+L |
| Right aligned | Ctrl+R | 靠右 | Ctrl+R |
| Justified | Ctrl+J | 兩端齊 | Ctrl+J |

#### 5.6.7 Special scenarios

**Special scenarios**

1. When a UI reference appears in a string from an msi installer and the string uses square brackets, use [\\[] for [ , and [\\]] for ]. Because Literary Chinese encloses UI terms in 「」, this escape is only needed when the source requires square brackets.

Example:

| Source text | Literary Chinese text | Notes |
| --- | --- | --- |
| Please click OK to continue. | 請擇「善」以續。 | Preferred: 「」 needs no escaping in msi files. |
| Please click [OK] to continue. (brackets required by the product) | 請擇 [\\[]善[\\]] 以續。 | This is because in msi files, variables are enclosed in [ ]. Therefore, we need to escape the brackets. |

2. Property names do not need to be enclosed in 「」.

Example:

| Source text | Literary Chinese text |
| --- | --- |
| The ProcessName property contains the name of the process. | ProcessName 屬性載處理程序之名。 |

#### 5.6.8 User interface

When localizing UI terms in software strings, enclose UI terms with corner brackets (「」). As for UI terms in documentation and online help, move the UI out of the `<bold>`, `<italic>` or `<ui>` tags, and enclose it with corner brackets (「」).

Example:

| Source text | Literary Chinese text | Notes |
| --- | --- | --- |
| In `<embeddedLabel>`RFID Manager`</embeddedLabel>`, under the `<ui>`Processes`</ui>` node, right-click the RFID process, and then click `<ui>`Stop`</ui>`. | 於「RFID 管理員」`<embeddedLabel></embeddedLabel>`之「處理序」`<ui></ui>`節點下，以右鍵擊「RFID 處理程序」，而後擇「止」`<ui></ui>`。 | See the position of the UI entries and the tags. |

Notes: When program names or the word "Control Panel" appear in English text, those terms should be enclosed with corner brackets (「」) only when they are used as a command to run.

The following table lists the types of items that need to be enclosed and need not to be enclosed in 「」.

| Type | Need 「」? | English text | Translated text |
| --- | --- | --- | --- |
| Check box | Y | Select the Match Case check box. | 擇「別大小寫」核取方塊。 |
| Combo box | Y | In the Font Size box, type or select the size you want to use. | 於「字型大小」下拉方塊中，輸或擇所欲用之大小。 |
| Command button | Y | Click OK. | 擇「善」。 |
| Menu | Y | The File menu | 「檔」選單 |
| Windows | Y | Untitled - Notepad window | 「無題 - 記事本」之窗 |
| Folder | Y | My Favorites | 「我的最愛」 |
| Field | Y | the Form field | 「表單」欄 |
| Button | Y | the Unfold button | 「展開」鈕 |
| Tab | Y | On the Tools menu, click Options, and then click the View tab. | 於「工具」選單中，依次擇「選項」及「檢視」頁籤。 |
| List box | Y | the Files of type list box | 「檔案類型」清單方塊 |
| Views | Y | Full Screen view | 「全螢幕」檢視 |
| Option button | Y | Select the Landscape option. | 擇「橫向」選項。 |
| Dialog box | Y | The Options dialog box | 「選項」對話方塊 |
| Icon | N | Click the Microsoft Edge icon. | 擇 Microsoft Edge 圖示。 |
| View (not capitalized) | N | Switch to normal view. | 轉至標準檢視。 |
| Window (not capitalized) | N | ... in the document window ... | 於文件之窗中 |
| Program or group | N | ... Microsoft Edge shows the file structure. Click Microsoft Edge to open it. | ... Microsoft Edge 示檔之結構。擇 Microsoft Edge 以開之。 |
| File | N | Open the Letter to Joe file | 開 Letter to Joe 檔 -或- 開「致喬書」檔 |
| Location | N | C:\folder1\file.ext | C:\folder1\file.ext |
| URL | N | Please link to http://www.microsoft.com/taiwan/ for the detailed information. | 欲詳，請連至 http://www.microsoft.com/taiwan/ 覽之。 |

### 5.7 Voice video considerations

A good product or tutorial video addresses only one intent (one customer problem), is not too long, has high audio quality, has visuals that add to the information, and uses the right language variant/dialect/accent in voiceover.

Literary Chinese is a written language without a standard spoken form of its own. For voice-over, read Literary Chinese in **Standard Mandarin (國語) with the readings given in the Ministry of Education's Revised Mandarin Chinese Dictionary**, unless the product specifies another Sinitic reading tradition (e.g. Cantonese, Hokkien literary readings) for a regional audience. Write scripts that are easy to understand by ear: Literary Chinese read aloud is much harder to follow than in print, so voice-over scripts should use shorter sentences and more disyllabic words than on-screen text.

**Successful techniques for voicing video content**

- **Focus on the intent.** Show the best way to achieve the most common task and stick to it.
- **Show empathy.** Understand and acknowledge the viewer's situation.
- **Use SEO (Search Engine Optimization).** Include search phrases in the title, description, and headers so that people can easily find the topic. Note that users often search in Modern Chinese; include the Modern Chinese keyword in the description where possible.
- **Talk to the customer as if they are next to you,** watching you explain the content.
- **Record a scratch audio file.** Check for length, pace and clarity.

#### 5.7.1 English pronunciation

Generally speaking, English terms and product names left unlocalized in target material should be pronounced the English way. For instance, Microsoft must be pronounced the English way. However, when Mandarin has an established pronunciation for some common term, the local pronunciation should be used.

| Example | Phonetics | Comment |
| --- | --- | --- |
| SecurID | [sɪˈkjʊər aɪ diː] | 讀如英文 Secure ID |
| .NET | [dot net] | . reads as dot |
| Skype | [skaɪp] | Product names are always pronounced the way they are pronounced in the source language |
| Azure | [ˈæʒɚ] | Product names are always pronounced the way they are pronounced in the source language |

For characters with a literary reading (文讀) that differs from the common reading, use the reading given in the Revised Mandarin Chinese Dictionary for that sense (e.g. 說 shuō "to say," but 說 shuì "to persuade"; 乘 chéng "to ride," 乘 shèng, the measure word for war chariots, as in 千乘之國). Do not use pseudo-ancient pronunciations.

**Acronyms and abbreviations**

If acronyms are pronounced like real words, read them as common English words (For example, RADIUS should be pronounced as [ˈreɪdiəs]). Be careful only to use approved acronyms and abbreviations of terms. Do not use abbreviated forms of fictitious names that appear elsewhere in the documentation in their full form. Other abbreviations which cannot be read like real words, they should be pronounced letter by letter (For example: HTML should be pronounced as H,T,M,L).

**URLs**

"http://" should be left out; the rest of the URL should be read entirely.

"www" should be pronounced as "triple w" or "w,w,w."

The "dot" can be pronounced the Chinese way "點."

| Example | Phonetics | Comment |
| --- | --- | --- |
| http://www.microsoft.com/tw | w,w,w 點 Microsoft 點 com 斜線 tw | 英文之詞，依英文讀之 |

**Punctuation marks**

Most punctuation marks are naturally implied by the sound of voice, e.g. ？！：；，

En Dash (–) are used to emphasize an isolated element. It should be pronounced as a comma, i.e. as a short pause.

**Special characters**

Pronounce special characters such as / \ ˘ < > + - using their Chinese (Traditional) names (斜線、反斜線、小於、大於、加、減).

#### 5.7.2 Tone

Use a tone matching the target audience, e.g. a more informal, playful and inspiring tone may be used for Rune and similar consumer apps, or formal, informative, and factual in technical texts etc.

The tone to be used when localizing in Literary Chinese should be elegant, plain and friendly (雅而不澀，簡而有禮). When translating software strings and help resources, never talk down to the users and never show off erudition; instead, use a friendly tone. Imagine you are helping a friend to get started with the product, writing them a short note. The goal is to make users feel comfortable using Rune. In games, a playful tone is welcome, as the Minecraft translation shows, but the playfulness should come from apt word choice, not from parody of classical style.

#### 5.7.3 Video voice checklist

**Topic and script**

- Apply the following Rune voice principles:
    - Single intent
    - Clarity
    - Everyday language (for Literary Chinese: plain 淺近文言)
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
