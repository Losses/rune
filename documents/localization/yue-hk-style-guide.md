# Rune Localization Style Guide: Cantonese (Hong Kong SAR)

> This is the **Rune** localization style guide for Cantonese (Hong Kong SAR, `yue-Hant-HK`; ARB locale `intl_zh_Hant_YUE.arb`). It is independently authored and expanded for Rune based on the structure and conventions of the Microsoft Chinese (Simplified) and Chinese (Traditional) localization style guides, and is not an official Microsoft publication. Where this guide conflicts with Rune's project glossary or a Rune-specific localization instruction, Rune's project terminology takes precedence.

## Table of Contents

- [1 Welcome](#1-welcome)
  - [1.1 Reference material](#11-reference-material)
- [2 Rune voice (adapted from Microsoft voice)](#2-rune-voice-adapted-from-microsoft-voice)
  - [2.1 Choices that reflect Rune voice](#21-choices-that-reflect-rune-voice)
    - [2.1.1 Flexibility](#211-flexibility)
    - [2.1.2 Register: written Cantonese](#212-register-written-cantonese)
    - [2.1.3 Words and phrases to avoid](#213-words-and-phrases-to-avoid)
    - [2.1.4 Word choice](#214-word-choice)
    - [2.1.5 Word-to-word translation](#215-word-to-word-translation)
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
    - [4.1.5 Cantonese characters (orthography)](#415-cantonese-characters-orthography)
    - [4.1.6 Conjunctions](#416-conjunctions)
    - [4.1.7 Contractions](#417-contractions)
    - [4.1.8 Font localization](#418-font-localization)
    - [4.1.9 Localizing colloquialism, idioms, and metaphors](#419-localizing-colloquialism-idioms-and-metaphors)
    - [4.1.10 Modifiers](#4110-modifiers)
    - [4.1.11 Nouns](#4111-nouns)
    - [4.1.12 Numbers](#4112-numbers)
    - [4.1.13 Prepositions](#4113-prepositions)
    - [4.1.14 Pronouns](#4114-pronouns)
    - [4.1.15 Punctuation](#4115-punctuation)
    - [4.1.16 Sentence-final particles](#4116-sentence-final-particles)
    - [4.1.17 Sentence fragments](#4117-sentence-fragments)
    - [4.1.18 Singular and plural](#4118-singular-and-plural)
    - [4.1.19 Spacing](#4119-spacing)
    - [4.1.20 Syntax](#4120-syntax)
    - [4.1.21 Verbs](#4121-verbs)
- [5 Localization considerations](#5-localization-considerations)
  - [5.1 Accessibility](#51-accessibility)
  - [5.2 Applications, products, and features](#52-applications-products-and-features)
  - [5.3 Copilot predefined prompts](#53-copilot-predefined-prompts)
  - [5.4 Trademarks](#54-trademarks)
  - [5.5 Localization rules for special URLs](#55-localization-rules-for-special-urls)
  - [5.6 Reference materials without translations](#56-reference-materials-without-translations)
  - [5.7 Software considerations](#57-software-considerations)
    - [5.7.1 Arrow keys](#571-arrow-keys)
    - [5.7.2 Error messages](#572-error-messages)
    - [5.7.3 Keyboard shortcuts](#573-keyboard-shortcuts)
    - [5.7.4 Keys](#574-keys)
    - [5.7.5 Numeric keypad](#575-numeric-keypad)
    - [5.7.6 Shortcut keys](#576-shortcut-keys)
    - [5.7.7 Special scenarios](#577-special-scenarios)
    - [5.7.8 User interface](#578-user-interface)
  - [5.8 Voice video considerations](#58-voice-video-considerations)
    - [5.8.1 English pronunciation](#581-english-pronunciation)
    - [5.8.2 Cantonese pronunciation](#582-cantonese-pronunciation)
    - [5.8.3 Tone](#583-tone)
    - [5.8.4 Video voice checklist](#584-video-voice-checklist)

## 1 Welcome

Welcome to the **Rune** Localization Style Guide for Cantonese (Hong Kong SAR). This guide will help you localize Rune's UI, documentation, and related content in a way that reflects Rune's voice—adapted from Microsoft's voice principles.

This guide applies to content released in the Cantonese locale (language tag `yue-Hant-HK`, ARB file `intl_zh_Hant_YUE.arb`), written in Traditional Chinese characters according to Hong Kong conventions. It doesn't apply to Standard Written Chinese for Hong Kong (`zh-HK`), which follows its own conventions.

Before you dive in:

- Make sure you understand the key tenets of Rune's voice (adapted from Microsoft voice).
- Familiarize yourself with the recommended style references in Cantonese.
- Understand the difference between written Cantonese (書面粵語) and Standard Written Chinese (書面語). See [2.1.2 Register: written Cantonese](#212-register-written-cantonese).

### 1.1 Reference material

Unless this style guide or Microsoft Terminology - Globalization | Microsoft Learn provides alternative instructions, use the orthography, grammar and terminology in the following publications:

**Normative references**

Adhere to these normative references. When more than one solution is possible, consult the other topics in this style guide for guidance.

1. Education Bureau (EDB), HKSAR Government: *Lexical Lists for Chinese Learning in Primary Schools in Hong Kong* 《香港小學學習字詞表》. Online: https://www.edbchinese.hk/lexlist
   Use it for standard character choice and Hong Kong vocabulary. Its entries list variant and simplified forms beside the recommended form, together with Cantonese and Putonghua readings. EDB publishes it as a reference list for primary schools, and it covers the characters and words of Standard Written Chinese. For the written forms of Cantonese words (嘅、咗、喺 and so on), follow [4.1.5 Cantonese characters (orthography)](#415-cantonese-characters-orthography) and 《粵典》.
2. Education Bureau (EDB), HKSAR Government: *List of Graphemes of Commonly-Used Chinese Characters* 《常用字字形表》 (2007 re-arranged edition, with Cantonese and Putonghua pronunciations and English explanations, 2012).
   Use it as the reference for Hong Kong character forms. Note that it describes handwritten (楷書) shapes. On screen, glyph shapes come from the font; see [4.1.5 Cantonese characters (orthography)](#415-cantonese-characters-orthography).
3. Digital Policy Office, HKSAR Government: *Hong Kong Supplementary Character Set – 2016* 《香港增補字符集－2016》 (HKSCS-2016). Common Chinese Language Interface website: https://www.ccli.gov.hk/
   Use it to confirm that Cantonese-specific characters (for example 嘅, 咗, 喺, 哋, 嚟, 㗎) are in the standard Hong Kong repertoire.
4. The Linguistic Society of Hong Kong (LSHK): *Jyutping Cantonese Romanization Scheme* 《香港語言學學會粵語拼音方案》(粵拼). https://lshk.org/jyutping-scheme/
   This guide uses Jyutping for all romanization and pronunciation notes.
5. The Chinese University of Hong Kong: *Chinese Character Database: With Word-formations Phonologically Disambiguated According to the Cantonese Dialect* 《粵語審音配詞字庫》. https://humanum.arts.cuhk.edu.hk/Lexis/lexi-can/
   Use it for standard Cantonese pronunciation in voiceover work.

**Informative references**

These sources may provide supplementary and background information.

1. Microsoft Terminology – Globalization | Microsoft Learn: https://learn.microsoft.com/en-us/globalization/reference/microsoft-terminology (approved Chinese (Hong Kong SAR) terms)
2. 《粵典》 words.hk (Cantonese dictionary with written forms, Jyutping and usage examples): https://words.hk/
3. Education Bureau: *ICT Glossary* (English–Chinese glossary of information and communication technology terms used in Hong Kong schools): https://www.edb.gov.hk/attachment/tc/curriculum-development/kla/technology-edu/resources/computer-edu/ICT_glossary.pdf
4. Department of Justice: *Combined DoJ Glossaries of Legal Terms* 《律政司法律詞彙合併版》 (for license terms, privacy statements and other legal text): https://www.glossary.doj.gov.hk/
5. The Hong Kong Polytechnic University, Chinese Language Centre: Cantonese pronunciation resources (common pronunciation problems, 懶音): https://www.polyu.edu.hk/clc/pronunciation/common_problems/starting_sound
6. Equal Opportunities Commission (平等機會委員會) (anti-discrimination ordinances and terminology): https://www.eoc.org.hk/

## 2 Rune voice (adapted from Microsoft voice)

Rune's product personality comes through in our voice and tone: what we say and how we say it. Inspired by Microsoft's Fluent design and voice principles, Rune's user experience hinges on crisp simplicity.

Three principles form the foundation of our voice:

- **Warm and relaxed:** We're natural. Less formal, more grounded in honest conversations. Occasionally, we're fun. (We know when to celebrate.)
- **Crisp and clear:** We're to the point. We write for scanning first, reading second. We make it simple above all.
- **Ready to lend a hand:** We show users we're on their side. We anticipate their real needs and offer helpful information at just the right time.

Rune's voice targets a broad set of listeners and users, from audiophiles and power users to casual listeners. Although content might be different for different audiences, the core voice principles are the same. However, keeping the audience in mind is essential: use technical terms where precision is needed, and use common, everyday words for general consumer UI.

These key elements of Rune's voice extend across Rune content for all language locales. For each language, the specific choices in style and tone that produce this voice are different.

### 2.1 Choices that reflect Rune voice

Translating into Cantonese in a way that reflects Rune's voice means choosing words and grammatical structures that reflect the same style as the source text. It also means considering the needs of the audience and the intent of the text.

The general style should be clear, friendly and concise. Cantonese is the everyday spoken language of Hong Kong, so a Cantonese locale has a natural advantage here: use the language that people actually use when they talk to a friend who is helping them, not the formal, technical language that is often used for technical and commercial content.

When you are localizing source text written in Rune's voice, feel free to choose words that aren't standard translations if you think that's the best way to stay true to the intent of the source text.

Because Rune's voice uses a more conversational style, literally translating the source text may produce target text that is not relevant to customers. To guide your translation, consider the intent of the text and what the customer needs to know to successfully complete the task.

The end users are of all ages and genders. Do not use any term or expression that is discriminating. Wording and tone in the translated text should not discriminate on the basis of gender, age, race, ethnicity, occupation, religion, political belief, place of origin, wealth or disability.

Always use 你 for "you." Cantonese has no honorific second-person pronoun in everyday use. 您 isn't part of spoken Cantonese and sounds stilted in written Cantonese. Show politeness with 請, a considerate tone and clear help instead. Use 你哋 for "you" (plural).

Example:

| English | Translation |
|---|---|
| You are now connected to the Internet. | 你而家已經連上互聯網喇。 |

#### 2.1.1 Flexibility

It's important for translators to modify or re-write translated strings so that they are more appropriate and natural to Cantonese-speaking customers. To do so, try to understand the whole intention of the sentences, paragraphs, and pages, and then re-write just like you are writing the contents yourselves. It will make the contents more natural for Cantonese users. Sometimes, you may need to remove any unnecessary contents.

| English example | Cantonese example | Comments |
|---|---|---|
| Drum roll... | 就嚟喇… | This string appears when finishing a set-up. It's a fun way to keep users waiting and build anticipation. 就嚟喇 ("almost there") keeps that feeling in natural Cantonese. If no natural equivalent fits, translate the intent (for example 請等等…) rather than forcing a pun. |
| All 3 records were created successfully | 3 條記錄已經建立晒。 | The aspect marker 晒 already means "all." 全部 3 條記錄都已經成功建立咗。 is correct but heavy. |
| Meet Windows. | 認識吓 Windows | The delimitative 吓 turns the imperative into a friendly invitation. |

#### 2.1.2 Register: written Cantonese

Most people in Hong Kong speak Cantonese but have traditionally written Standard Written Chinese (書面語), which follows Mandarin grammar and vocabulary. Written Cantonese (書面粵語, also called 粵語白話文 or 粵文) writes the spoken language as it is said. It's common in advertising, social media, comics and informal communication, and it's the register for the Cantonese locale.

Use Cantonese grammar, function words and everyday verbs throughout sentences. Keep technical terms aligned with Hong Kong Chinese terminology. Don't mix Standard Written Chinese function words (的、了、是、在、不、沒有、他、這) with Cantonese ones (嘅、咗、係、喺、唔、冇、佢、呢) in the same sentence.

| Content type | Register | Example |
|---|---|---|
| UI labels: buttons, menus, commands, tabs, column headers | Short, standard Hong Kong terms. No sentence-final particles. | 儲存、取消、設定、下一步、了解更多 |
| Messages, descriptions, tooltips, notifications, error messages | Cantonese grammar, neutral and friendly | 搵唔到呢個檔案。請檢查一下檔名，再試一次。 |
| Marketing, onboarding, tips, Copilot conversational responses | Cantonese, warmer. Sentence-final particles allowed sparingly. | 準備好晒，可以開始喇！ |
| Legal text: license terms, privacy statements, copyright strings | Standard Written Chinese following Hong Kong legal usage. Don't use written Cantonese in legally binding text. | 版權所有，不得轉載。 |
| Voiceover scripts | Spoken Cantonese with standard pronunciation. See [5.8 Voice video considerations](#58-voice-video-considerations). | 而家我哋一齊睇吓點樣設定。 |

Mixed register example:

| Avoid (mixed) | Use (Cantonese) | Comment |
|---|---|---|
| 你的檔案已經刪除咗。 | 你個檔案已經刪除咗。 | 的 (Standard Written Chinese) mixed with 咗 (Cantonese). Use 嘅, or a possessive classifier (你個檔案). |
| 請在下面輸入你嘅密碼。 | 請喺下面輸入你嘅密碼。 | 在 (Standard Written Chinese) mixed with 嘅. |

Fixed UI names and approved terms keep their approved wording even when it contains Standard Written Chinese morphemes (for example 「我的最愛」 or 「不適用」). Established compounds such as 不過、不同、目的 and 的士 are also fine.

#### 2.1.3 Words and phrases to avoid

Rune's voice avoids an unnecessarily formal tone. For Cantonese, most of the formal tone comes from Standard Written Chinese words used in a Cantonese sentence. The words or phrases to avoid and their equivalents in Cantonese Rune voice are listed below. Use 請 as necessary to make an instruction polite and clear.

| en-US source | Old word/phrase (Standard Written Chinese, avoid) | New word/phrase (Cantonese, use) |
|---|---|---|
| is / are | 是 | 係 |
| at / in (location) | 在 | 喺 |
| 's / of (possessive) | 的 | 嘅 |
| (completed action) | 了 | 咗 |
| not | 不 | 唔 |
| don't have; didn't | 沒有 | 冇 |
| he / she / it | 他、她、它 | 佢 |
| they | 他們、她們 | 佢哋 |
| this / that | 這、那 | 呢、嗰 |
| what | 甚麼、什麼 | 乜嘢、咩 |
| how | 怎樣、如何 | 點樣、點 |
| why | 為甚麼 | 點解 |
| where | 哪裏 | 邊度 |
| now | 現在 | 而家 |
| look / view | 看 | 睇 |
| find / look for | 找 | 搵 |
| take / get | 拿、取 | 攞 |
| give; let | 給、讓 | 畀 |
| thing; stuff | 東西 | 嘢 |
| some; a little | 一些、一點 | 一啲 |
| and (between nouns) | 和、與 | 同 |
| if | 倘若、若、假使 | 如果 |
| don't need to | 毋須、無需、不用 | 唔使 |
| later | 稍後 | 遲啲 |
| a moment | 片刻 | 一陣 |

#### 2.1.4 Word choice

**Terminology**

Use approved terminology from Microsoft Terminology where applicable, for example for key terms, technical terms, and product names. Where no Cantonese-specific term is approved, use the approved Chinese (Hong Kong SAR) term. Don't introduce Taiwan terms (for example 網路、軟體、列印) or mainland China terms (for example 設置、信息、視頻) where Hong Kong has its own established term.

Some approved Chinese (Hong Kong SAR) terms share their wording with Taiwan usage, for example 資料庫 (database), 核取方塊 (check box), 索引標籤 (tab), 執行個體 (instance) and 觸控式螢幕 (touchscreen). Where Microsoft Terminology approves such a term for the product, keep it, even if everyday Hong Kong speech prefers another word (數據庫、實例). The rule above applies to words that no approved term covers.

**Short word forms and everyday words**

Source text written in US English following Rune's voice prefers the short, simple words spoken in everyday conversations. In English, shorter words are generally friendlier and less formal. Short words also save space on screen and are easier to read quickly. Precise, well-chosen words add clarity, but it is important to be intentional about using everyday words that customers are accustomed to.

The following table lists default Hong Kong terms. If Microsoft Terminology approves a different term for your product, use the approved term.

| en-US source term | Cantonese term | Cantonese term usage |
|---|---|---|
| app, application | 應用程式 | Use 應用程式 for both "app" and "application." "App" may be used in marketing copy only if it's approved for the product. |
| PC | 電腦 | OK to use when talking about "personal computer." Use 你部電腦 instead of 你嘅 PC. |
| email | 電郵 | Use 電郵 in running text. Follow approved UI names where they differ. |
| online | 網上 | Not 線上. Use 在線 only for presence status (在線、離線). |
| Internet | 互聯網 | Not 網際網路 or 因特網. |
| network | 網絡 | Not 網路. |
| software / hardware | 軟件 / 硬件 | Not 軟體 / 硬體. |
| digital | 數碼 | Not 數位 or 數字. |
| user | 用戶 | Not 使用者 or 用家 in UI. 用家 is acceptable in marketing copy. |
| print | 打印 | Not 列印. |
| photo, picture | 相、相片 | 張相 in running text, 相片 in labels. |
| video | 影片 | 條片 is acceptable in conversational copy. |
| USB flash drive | USB 手指 | Everyday Hong Kong term for consumer content. Follow the approved term in technical UI. Not U 盤. |
| mobile device | 流動裝置 | Not 行動裝置 or 移動設備. Use 手機 for "phone." |
| text message, SMS | 短訊 | Not 簡訊 or 短信. |
| upload / download | 上載 / 下載 | Not 上傳. |
| sign in | 登入 | Not 登錄. |
| privacy | 私隱 | Not 隱私. 私隱 is the Hong Kong statutory term, as in the Personal Data (Privacy) Ordinance 《個人資料（私隱）條例》. |
| settings | 設定 | Not 設置. |
| support | 支援 | For technical support. In Hong Kong usage, 支持 means backing or endorsement. |
| button | 按鈕 | Use 掣 only for physical buttons or switches (for example 電源掣) in conversational content. |
| select (in a sentence) | 揀 | Use 選擇 in labels. |
| press, click, tap (in a sentence) | 撳 | For buttons and keys. See [3.2 Accessibility](#32-accessibility). |
| check / clear (a check box) | 剔選 / 取消剔選 | Hong Kong everyday term, for example 剔選「記住我」。 |
| uppercase / lowercase | 大楷 / 細楷 | 密碼有分大細楷。 In technical UI, use the approved term (大寫 / 小寫) if one exists. |
| customer service | 客戶服務、客服 | 客服 is fine in running text. |

#### 2.1.5 Word-to-word translation

To achieve a fluent translation, word-to-word translation should be avoided. If texts are translated directly without overall understanding of the paragraph or the page, the contents will not be natural and even ridiculous. And our customers will not come again.

Strict word-to-word translation would make the tone stiff and unnatural. Thus, it is paramount to check the source text in the live pages in order to avoid translating simply a list of strings without context. The text may be split into different sentences if necessary, simplified. Sometimes you can omit descriptors to make the text snappier.

| English text | Correct Cantonese translation | Incorrect Cantonese translation |
|---|---|---|
| Reflect your individuality | 展現你嘅個性 | 反映你嘅個人性 |
| Serious. Fun. | 認真得嚟又好玩。 | 嚴肅。有趣。 |
| In short, your stuff and your info isn't limited to any single PC or device. Because you're bigger than any box. | 總之，你啲嘢同資料唔會局限喺任何一部電腦或者裝置。你嘅世界，唔止一部機咁大。 | 簡而言之，你嘅東西同你嘅資訊唔限於任何單一嘅電腦或裝置。因為你比任何盒子都大。 |
| The best of work and play. | 工作娛樂，兩樣都盡興。 | 工作同玩樂嘅最好。 |
| For surfing the web with lightning speed … | 想極速上網… | 為咗用閃電速度喺網上衝浪… |

### 2.2 Sample voice text

The source and target phrase samples in the following sections illustrate the intent of Rune's voice (adapted from Microsoft voice).

#### 2.2.1 Address the user to take action

In most cases, adding 請 before imperative verbs makes the voice polite and the meaning clear. For example, 請輸入密碼 is better than 輸入密碼 in a message. Labels such as buttons don't need 請.

| US English | Cantonese target | Explanation |
|---|---|---|
| The password isn't correct, so try again. Passwords are case-sensitive. | 密碼唔啱，請再試一次。密碼有分大細楷。 | The user has entered an incorrect password, so provide the user with a short and friendly message with the action to try again. |
| This product key didn't work. Check it and try again. | 呢個產品金鑰用唔到。請檢查一下，再試一次。 | The user has entered an incorrect product key. The message casually and politely asks the user to check it and try again. 檢查一下 softens the request. |
| All ready to go | 準備好晒，可以開始喇 | Casual and short message to inform the user that setup has completed and the system is ready to use. 晒 ("all") and 喇 (new situation) do the work of "all ready to go." |
| Would you like to continue? | 要唔要繼續？ | The A-not-A question (要唔要) is the natural Cantonese yes/no question. 你係咪要繼續？ also works. Avoid 你是否要繼續？ (Standard Written Chinese) and 你要繼續嗎？ |
| Give your PC a name—any name you want. If you want to change the background color, turn high contrast off in PC settings. | 幫你部電腦改個名，乜名都得。如果想改背景顏色，請喺「電腦設定」度關閉高對比。 | Address the user directly to take the necessary action. 乜名都得 conveys "any name you want," and the em dash is removed. |

#### 2.2.2 Explanatory text and providing support

| US English | Cantonese target | Explanation |
|---|---|---|
| The updates are installed, but Windows 10 Setup needs to restart for them to work. After it restarts, we'll keep going from where we left off. | 已經裝好更新，不過 Windows 10 安裝程式要重新啟動，更新先會生效。重新啟動之後，我哋會由啱先停低嘅地方繼續。 | The language is natural, the way people talk. In this case voice is reassuring, letting the user know that we're doing the work. Use of 我哋 ("we") provides a more personal feel. |
| If you restart now, you and any other people using this PC could lose unsaved work. | 如果而家重新啟動，你同其他用緊呢部電腦嘅人都可能會冇咗未儲存嘅工作。 | Voice is clear and natural, informing the user what will happen if this action is taken. |
| This document will be automatically moved to the right library and folder after you correct invalid or missing properties. | 你改正咗無效或者缺少嘅屬性之後，呢份文件會自動搬去啱嘅文件庫同資料夾。 | Voice talks to the user informatively and directly about the action that will be taken. |
| Something bad happened! Unable to locate downloaded files to create your bootable USB flash drive. | 出咗問題！搵唔到下載咗嘅檔案，冇辦法建立可以開機嘅 USB 手指。 | Without complexity and using short sentences, inform the user what has happened. |

#### 2.2.3 Promoting a feature

| US English | Cantonese target | Explanation |
|---|---|---|
| Picture password is a new way to help you protect your touchscreen PC. You choose the picture—and the gestures you use with it—to create a password that's uniquely yours. | 圖片密碼係保護你部觸控式螢幕電腦嘅新方法。你自己揀一張相，再揀配合佢使用嘅手勢，就可以設定一個專屬你嘅密碼。 | Avoid the em dash. Restructure the sentence, or use commas or parentheses instead. You can also start a new sentence. |
| Let apps give you personalized content based on your PC's location, name, account picture, and other domain info. | 畀應用程式根據你部電腦嘅位置、名稱、帳戶相片同其他網域資料，為你提供個人化內容。 | Promoting the use of apps. 畀 means "let," and everyday words such as 你部電腦 add familiarity. |

#### 2.2.4 Providing how-to guidelines

| US English | Cantonese target | Explanation |
|---|---|---|
| To go back and save your work, click Cancel and finish what you need to. | 如果想返去儲存你嘅工作，請撳「取消」，再完成你要做嘅嘢。 | Short and clear action using the second person pronoun. |
| To confirm your current picture password, just watch the replay and trace the example gestures shown on your picture. | 要確認你而家嘅圖片密碼，只要睇重播，再跟住圖片上面顯示嘅示範手勢畫一次就得。 | Voice is simple and natural. The user isn't overloaded with information; we tell them only what they need to know to make a decision. |
| It's time to enter the product key. When you connect to the Internet, we'll activate Windows for you. | 係時候輸入產品金鑰喇。連上互聯網之後，我哋會幫你啟用 Windows。 | Speak to the user directly and naturally, with clear actions to enter the product key. 幫你 ("for you") sounds helpful, not mechanical. |

## 3 Inclusive language

Rune reaches listeners around the globe, so it's critical that all our communications are inclusive and diverse. These guidelines provide examples on how to use inclusive language and avoid habits that may unintentionally lead to marginalization, offense, misrepresentation, or the perpetuation of stereotypes.

**General guidelines**

**Comply with local language laws.** In Hong Kong, these include the Official Languages Ordinance (Cap. 5) and the four anti-discrimination ordinances enforced by the Equal Opportunities Commission: the Sex Discrimination Ordinance (Cap. 480), the Disability Discrimination Ordinance (Cap. 487), the Family Status Discrimination Ordinance (Cap. 527) and the Race Discrimination Ordinance (Cap. 602).

**Use plain language.** Use straightforward, concrete, and familiar words. Plain and accessible language will help people of all learning levels and abilities. Some examples include using several clear words instead of one complicated term or concept.

**Be mindful when you refer to various parts of the world.** If you name cities, countries, or regions in examples, make sure they're not politically disputed. In examples that refer to several regions, use equivalent references, for example, don't mix countries with states or continents. Use 國家/地區 for "country/region." Follow Microsoft geopolitical guidance for place names.

**In text and images, represent diverse perspectives and circumstances.** Depict a variety of people from all walks of life participating fully in activities. Show people in a wide variety of professions, educational settings, locales, and economic settings. Hong Kong is home to people of many ethnicities and languages; reflect that in names and scenarios.

**Don't generalize or stereotype people by region, culture, age, or gender,** not even if the stereotype is positive. For example, when representing job roles, choose names that reflect a variety of gender identities and cultural backgrounds.

**Don't use profane or derogatory terms.** Cantonese has a rich vocabulary of colloquial labels for groups of people. Many of them are derogatory even when they're used casually in speech.

**Don't use slang that could be considered cultural appropriation.**

**Don't use terms that may carry unconscious racial bias or terms associated with military actions, politics, or controversial historical events and eras.**

| Use this (English) | Not this (English) | Use this (Cantonese) | Not this (Cantonese) |
|---|---|---|---|
| primary/subordinate | master/slave | 主要/次要 | 主/從 |
| blocklist/allowlist | blacklist/whitelist | 封鎖清單/允許清單 | 黑名單/白名單 |
| perimeter network | demilitarized zone (DMZ) | 周邊網絡 | 非軍事區 (DMZ) |
| stop responding | hang | 冇回應 | 死機、hang 機 |
| everyone; colleagues | guys; ladies and gentlemen | 大家、各位、同事 | 各位兄弟、各位先生女士 |
| parent | mother or father | 家長 | 阿爸或者阿媽 |
| foreign domestic helper | (derogatory slang) | 外籍家庭傭工、外傭 | 賓妹 |
| people of South Asian descent | (derogatory slang) | 南亞裔人士 | 阿差 |
| foreign nationals | (derogatory slang) | 外籍人士 | 鬼佬、鬼妹 |
| people from the Chinese mainland | (derogatory slang) | 內地人士 | 大陸佬 |
| older people | (derogatory slang) | 長者 | 老嘢、伯爺公 |
| person with a mental health condition | (derogatory slang) | 精神病康復者、有精神健康需要嘅人士 | 黐線佬、癲佬 |

### 3.1 Avoid gender bias

Use gender-neutral alternatives for common terms. Avoid the use of compounds containing gender-specific terms.

The table below contains examples of gender-biased words or compounds that should be avoided in Cantonese and the alternative that should be used to promote gender-inclusivity.

| Use this | Not this | Comments |
|---|---|---|
| 空中服務員 | 空姐、空少 | Use the job title, not a gendered colloquial term. |
| 護士 | 姑娘 | 姑娘 is the everyday Hong Kong term of address for nurses and assumes the nurse is a woman. |
| 警務人員 | 差佬 | 差佬 is colloquial and male-marked. |
| 照顧者、持家者 | 師奶、家庭主婦 | 師奶 stereotypes married women. |
| 單身人士 | 剩女、老姑婆 | Derogatory and gendered. |
| 有魄力嘅人 | 女強人、男人婆 | Don't mark assertiveness as unusual for a gender. |
| 外行人 | 門外漢 | Avoid generic references with the male suffix 漢. |
| 售貨員 | 男售貨員、女售貨員 | Avoid specifically indicating gender. |

When presenting generalization, use 大家, 各位 or 啲 + noun (for example 啲用戶). Don't attach 們 to nouns (用戶們); it's Standard Written Chinese and sounds stilted in Cantonese.

Cantonese has an advantage here: the spoken third-person pronoun 佢 and its plural 佢哋 are gender-neutral. In written Cantonese, don't use the gendered Standard Written Chinese pronouns 他, 她, 他們 or 她們. Even so, avoid pronouns in generic references where you can:

- Omit the pronoun (for example 份文件 instead of 佢嘅文件).
- Use 自己 for "their own" (for example 自己嘅開發環境).
- Refer to a person's role (讀者, 員工, 顧客, 客戶 or 用戶).
- Use 對方 for "the other person," or 人員 or 個人.

| Use this (English) | Not this (English) | Use this (Cantonese) | Not this (Cantonese) |
|---|---|---|---|
| A user with the appropriate rights can set other users' passwords. | If the user has the appropriate rights, he can set other users' passwords. | 有適當權限嘅用戶可以設定其他用戶嘅密碼。 | 如果用戶有適當權限，他就可以設定其他用戶嘅密碼。 |
| Developers need access to servers in their development environments, but they don't need access to the servers in Azure. | A developer needs access to servers in his development environment, but he doesn't need access to the servers in Azure. | 開發人員需要存取自己開發環境入面嘅伺服器，但唔需要存取 Azure 入面嘅伺服器。 | 開發人員需要存取他嘅開發環境入面嘅伺服器，但他唔需要存取 Azure 入面嘅伺服器。 |
| When the author opens the document … | When the author opens her document … | 作者打開文件嘅時候… | 作者打開她嘅文件嘅時候… |
| To call someone, select the person's name, select Make a phone call, and then choose the number you'd like to dial. | To call someone, select his name, select Make a phone call, and then select his number. | 要打電話畀人，請揀對方嘅名，揀「打電話」，再揀你想撥打嘅號碼。 | 要打電話畀人，請揀他嘅名，揀「打電話」，再揀他嘅號碼。 |

When you're writing about a real person, 佢 is appropriate whatever the person's gender. If the content quotes a person who uses a specific pronoun in another language, keep it in that quotation.

**Note:** Gender-neutral language should be used in new products and content going forward, but it's acceptable that we don't update all existing or legacy material.

### 3.2 Accessibility

Rune is built to empower everyone, including people with disabilities, to enjoy and manage their music effortlessly.

**Focus on people, not disabilities.** Don't use words that imply pity, such as 患有, 受…之苦 or 慘. The preferred option is not to mention a disability unless it's relevant. Hong Kong legislation and the Equal Opportunities Commission use 殘疾人士 and 非殘疾人士; follow that usage.

| Use this (English) | Not this (English) | Use this (Cantonese) | Not this (Cantonese) |
|---|---|---|---|
| person with a disability | handicapped; the disabled | 殘疾人士 | 殘廢 |
| person without a disability | normal person; healthy person | 非殘疾人士 | 正常人、健康人 |
| person who is blind; person with low vision | the blind | 失明人士、視障人士 | 盲公、盲妹 |
| person who is deaf; person with hearing loss | hearing impaired | 失聰人士、聽障人士 | 聾佬 |
| person with an intellectual disability | mentally retarded | 智障人士 | 弱智、低能 |
| quick check; confidence check | sanity check | 快速檢查、信心檢查 | 健全性檢查 |

**Use generic verbs that apply to all input methods and devices.** In procedures and instructions, avoid verbs that don't make sense with alternative input methods used for accessibility. In Cantonese, use 揀 ("select," for options, files, list items, tabs and menu commands) and 撳 ("press," for buttons, including toolbar buttons and icons, and keys). Both work for a mouse, a touchscreen, a keyboard or a switch device. Name the device only when the procedure really depends on it.

| Use this (English) | Not this (English) | Use this (Cantonese) | Not this (Cantonese) |
|---|---|---|---|
| Select | Click | 揀、撳 | 按一下滑鼠、點擊、click |

**Keep paragraphs short and sentence structure simple**, aiming for one verb per sentence. Read text aloud and imagine it spoken by a screen reader.

**Spell out words like 同, 加 and 大約.** Screen readers can misread text that uses special characters like the ampersand (&), plus sign (+), and tilde (~).

| Use this | Not this |
|---|---|
| 請撳加號 | 請撳 + |
| 大約 10 至 20 分鐘 | ~10–20 分鐘 |

## 4 Language-specific standards

This part of the style guide contains information and guidelines specific to Cantonese.

### 4.1 Grammar, syntax and orthographic standards

This section includes information on how to apply the general language and syntax rules to Rune's UI, online content, and documentation.

#### 4.1.1 Abbreviations

**Common abbreviations**

You might need to abbreviate some words in the UI (mainly buttons or options names) due to lack of space. Cantonese words do not generally use abbreviations. When dealing with English abbreviations, apply the following general rules:

- Use of abbreviation is based on English source text.
- Abbreviation should not contain a space.
- If the source abbreviation does contain a space, use a non-breaking space (Ctrl+Shift+空格鍵 in Word) so that part of it doesn't move to the beginning of the next line.
- English abbreviations of months and days of the week are as follows:
  Month: Jan, Feb, Mar, Apr, May, Jun, Jul, Aug, Sep, Oct, Nov, Dec  
  Days of the week: Mon, Tue, Wed, Thu, Fri, Sat, Sun

List of common abbreviations:

| Expression | Acceptable abbreviation |
|---|---|
| Mon, Tue, Wed, Thu, Fri, Sat, Sun | 一、二、三、四、五、六、日 (calendar column headers); 星期一、星期二 … 星期日 (running text) |
| Jan, Feb … Dec | 1月、2月 … 12月 |

The following shortened Chinese forms are standard in Hong Kong and are preferred in the Cantonese locale:

| Full form | Preferred short form | Comment |
|---|---|---|
| 電子郵件 | 電郵 | Follow approved UI names where they differ. |
| 個人電腦 | 電腦 | |
| 流動電話 | 手機 | |
| 短訊息服務 | 短訊 | |
| 香港特別行政區 | 香港 | Keep the full form in legal and formal text. |

Don't abbreviate such words as follows:

- Do not abbreviate Microsoft as MS when Microsoft is a part of product names.
- Do not abbreviate Visual Studio as VS in product names.
- Do not abbreviate operating system names.

Example:

| Error example | Correct example (+) |
|---|---|
| Win Server 2022 | Windows Server 2022 |
| Win 11 | Windows 11 |
| VS 2022 | Visual Studio 2022 |

Translating some abbreviations depends on the context.

Example:

| English | Translation (+) |
|---|---|
| US Dollar | 美元 |
| HK Dollar | 港元 (formal text); HK$ (amounts, for example HK$1,280.50) |
| US Product | 美國嘅產品 |

#### 4.1.2 Acronyms

Acronyms are words made up of the initial letters of major parts of a compound term. Some well-known examples are WYSIWYG (What You See Is What You Get), DNS (Domain Name Server) or HTML (Hypertext Markup Language).

Cantonese words do not generally use acronyms. When dealing with English acronyms, apply the following general rules:

- If an acronym is used alone, leave it as it is. Don't add the full name, even if the full name is well known.
- If an acronym follows a full name, use this format: Chinese full name (English acronym).
- If an acronym is used in a title, don't write out the full form of the acronym.
- Acronym letters should be all uppercase unless the source text uses lowercase officially (like "IPv4") or Microsoft Terminology specifies otherwise.
- If "s" is added at the end of an English acronym to mark the plural, drop the "s" in Cantonese and use a classifier instead.

Example:

| English text | Error example | Correct example |
|---|---|---|
| HID | 人性化介面裝置 (HID) | HID |
| Human Interface Device, HID | HID，人性化介面裝置 | 人性化介面裝置 (HID) |
| Human Interface Device, HID | 人性化介面裝置 (Human Interface Device，HID) | 人性化介面裝置 (HID) |

| English text | Error example | Correction |
|---|---|---|
| several IFSs | 幾個 IFSs | 幾個 IFS |
| three OEMs | 3 間 OEMs | 3 間 OEM |

**Localized acronyms**

| en-US source | Cantonese target |
|---|---|
| AM | 上午 |
| PM | 下午 |
| ID | 識別碼 (or ID where Microsoft Terminology approves it, for example 用戶 ID) |
| FAQ | 常見問題 |
| N/A | 不適用 |

In system date and time formats, use 上午 and 下午. In conversational content (marketing copy, Copilot responses, voiceover), you can use the everyday Cantonese time-of-day words instead:

- Use 凌晨 for 12:00 AM – 5:59 AM
- Use 朝早 for 6:00 AM – 11:59 AM
- Use 中午 for 12:00 PM – 12:59 PM
- Use 下晝 for 1:00 PM – 5:59 PM
- Use 夜晚 for 6:00 PM – 11:59 PM

**Unlocalized acronyms**

| en-US source | Cantonese target |
|---|---|
| HDMI | HDMI |
| MB | MB |
| GB | GB |
| USB | USB |
| PIN | PIN |

#### 4.1.3 Adjectives

Generic information on adjectives (stative verbs) can be found in any Cantonese grammar reference. Note that Cantonese adjectives can take aspect markers like verbs (for example 快咗, "has become faster"), and that degree adverbs commonly come before them (好快、幾方便、咁簡單).

Generally, don't use 最好, 最強, 唯一 and similar absolute claims unless they're substantiated and approved. Unsubstantiated claims in marketing can mislead customers.

**Possessive adjectives**

The frequent use of possessives is a feature of the English language. In Cantonese, avoid translating every possessive adjective, even if it is present in English. Cantonese also has a natural alternative to 嘅: the possessive classifier construction, possessor + classifier + noun (你部電腦, 你個帳戶, 我哋份報告). It's shorter and more colloquial than 你嘅電腦.

Example:

| Source | Preferred target (+) | Avoid (-) |
|---|---|---|
| You can publish an existing application to the Web. Not all desktop database features are supported on the Web, so you may have to adjust some features of your application. | 你可以將現有嘅應用程式發佈到 Web，不過唔係所有桌面資料庫功能都支援 Web，所以你可能要調整應用程式嘅部分功能。 | 你可以將你現有嘅應用程式發佈到 Web，不過唔係所有桌面資料庫功能都支援 Web，所以你可能要調整你嘅應用程式嘅一啲功能。 |
| Give your PC a name. | 幫你部電腦改個名。 | 為你嘅電腦改一個名。 |

Also, avoid using too many 嘅 in a sentence. If the meaning is not affected, omit 嘅 for readability, or restructure the sentence. Standard Written Chinese sometimes changes 的…的 into 之…的; don't do this in Cantonese, because 之 is literary. Restructure instead.

Example:

| Source | Preferred target (+) | Avoid (-) |
|---|---|---|
| Although some desktop database features do not translate to the Web, you can do many of the same things by using new features, such as calculated fields and data macros. | 雖然有啲桌面資料庫功能冇轉換到 Web，不過你可以用新功能（例如計算欄位同資料巨集）做到好多同樣嘅嘢。 | 雖然有啲桌面資料庫嘅功能冇轉換到 Web，不過你可以用新嘅功能（例如計算欄位同資料巨集）做到好多同樣嘅嘢。 |
| Add a page to My Content on your My Site. | 將網頁加入「我的網站」入面嘅「我的內容」。 | 將網頁加入你嘅「我的網站」上面嘅「我的內容」。 |

#### 4.1.4 Articles

For most cases, there is no need to translate articles into Cantonese for fluency and conciseness. Cantonese has two grammatical tools that do the work of articles:

- **Bare classifier for "the":** a classifier + noun at the start of a sentence is definite. 個檔案已經刪除咗 means "The file has been deleted." Adding 一 makes the noun indefinite.
- **有 for "a/an":** Cantonese doesn't start a sentence with an indefinite noun phrase. Introduce new, indefinite things with 有.

But if it is important to emphasize the noun so that the reader does not get confused, then it is suggested to translate the articles, usually as 一 + classifier, or with 呢 / 嗰 ("this" / "that").

Example:

| Source | Preferred target | Avoid | Comment |
|---|---|---|---|
| Alternatively, you can create a new permission level to contain a specific set of permissions that you specify. | (+) 你亦都可以建立一個新嘅權限等級，用嚟包含你指定嘅一組權限。 | (-) 你亦都可以建立新權限等級，包含你指定嘅特定權限組。 | 特定權限組 might mislead the readers to think there is more than one set of permissions. Therefore, "a" is translated. |
| The file has been deleted. | (+) 個檔案已經刪除咗。 | (-) 一個檔案已經刪除咗。 | The bare classifier (個檔案) means "the file." 一個檔案 means "a file." |
| A new version is available. | (+) 有新版本。 | (-) 一個新版本可用。 | Introduce an indefinite subject with 有. |

**Unlocalized feature names**

Rune product names, third-party product names, and non-translated feature names are used without definite or indefinite articles in English. In Cantonese, we use the same names as English.

**Localized feature names**

Do not contain any article in translated feature names.

**Articles for English borrowed terms**

When faced with an English loan word used in Rune or related software, consider the following options:

- **Motivation:** Does the English word have any formally motivated features that would allow a straightforward choice of classifier in Cantonese?
- **Analogy:** Is there an equivalent Cantonese term whose classifier could be used?
- **Frequency:** Is the term used in other technical documentation? If so, what classifier is used most often?

The internet may be a helpful reference here.

Always consult Microsoft Terminology - Globalization | Microsoft Learn to confirm the use of a new loan word and its proper classifier to avoid inconsistencies.

#### 4.1.5 Cantonese characters (orthography)

Many Cantonese words have more than one written form in everyday use, including homophone substitutes and Latin letters. Use the forms in the table below consistently. They follow the forms used in major Cantonese dictionaries (《粵典》 words.hk and 《粵語審音配詞字庫》), and all of them are in Unicode (ISO/IEC 10646) and in the standard Hong Kong repertoire (common Chinese characters plus HKSCS-2016). HKSCS-2016 is referenced to ISO/IEC 10646 only. Characters added since HKSCS-2008 have no Big5 code, so don't rely on Big5 encoding.

| Meaning | Use | Jyutping | Not this | Example |
|---|---|---|---|---|
| possessive / attributive marker | 嘅 | ge3 | 既、ge | 你嘅帳戶 |
| perfective (completed action) | 咗 | zo2 | 左、jo | 已經儲存咗 |
| at, in; to be located | 喺 | hai2 | 係、響 | 儲存喺 OneDrive |
| to be (copula) | 係 | hai6 | 是 | 呢個係預設設定 |
| plural suffix for pronouns | 哋 | dei6 | 地、D | 我哋、你哋、佢哋 |
| come; (in order) to | 嚟 | lei4 | 黎、離 | 用嚟備份檔案 |
| some; plural / definite marker | 啲 | di1 | D、的 | 啲檔案、一啲設定 |
| thing; stuff | 嘢 | je5 | 野 | 你要做嘅嘢 |
| don't have; didn't | 冇 | mou5 | 無、毛 | 冇網絡連線 |
| he, she, it; him, her | 佢 | keoi5 | 他、她、渠 | 佢會自動更新 |
| give; let; (passive marker) | 畀 | bei2 | 俾、比、被 | 畀應用程式存取你嘅位置 |
| look; watch; read | 睇 | tai2 | 體、tai | 睇吓說明 |
| find; look for | 搵 | wan2 | 揾 (common variant, also the simplified form; use 搵 consistently) | 搵唔到檔案 |
| take; get | 攞 | lo2 | 羅、囉 | 攞返你嘅密碼 |
| choose; select | 揀 | gaan2 | 簡、柬 | 揀「確定」 |
| press | 撳 | gam6 | 㩒 (variant; use 撳 consistently), 禁 | 撳 Enter 鍵 |
| this | 呢 | ni1 (also nei1) | 依、尼 | 呢個檔案 |
| that | 嗰 | go2 | 果 | 嗰個視窗 |
| now | 而家 | ji4 gaa1 | 依家、宜家 | 而家就開始 |
| no need to | 唔使 | m4 sai2 | 唔駛、唔洗 | 唔使重新啟動 |
| not | 唔 | m4 | 吾、5 | 唔可以 |
| correct; just right | 啱 | ngaam1 | 岩 | 密碼唔啱 |
| done; sorted | 搞掂 | gaau2 dim6 | 搞店、搞定 | 搞掂喇 |
| so (degree) | 咁 | gam3 | 甘 | 咁快 |
| like this; so, then (manner) | 噉 | gam2 | 咁 (in this sense), 甘 | 噉樣、噉就搞掂喇 |
| all; completely (after a verb) | 晒 | saai3 | 曬 (means "to dry in the sun"), 哂 | 更新晒 |
| think | 諗 | nam2 | 念、林 | 諗吓點樣做 |
| waste | 嘥 | saai1 | 晒 | 嘥時間 |
| a bit; try (delimitative) | 吓 | haa5 | 下 (ambiguous with "down" and "next") | 試吓、睇吓 |
| what | 乜嘢、咩 | mat1 je5, me1 | 物野、乜野、咩野 | 呢個係乜嘢？ |
| sentence-final: assertion | 㗎 | gaa3 | 架、嫁 | 可以隨時改返㗎 |
| sentence-final: new situation | 喇 | laa3 | 啦 (a different particle) | 搞掂喇 |

Notes:

- **係 and 喺** are often confused because both are read *hai*. 係 (hai6) means "to be." 喺 (hai2) means "at" or "in."
- **咁 and 噉** have different tones. 咁 (gam3) marks degree (咁快、咁方便). 噉 (gam2) marks manner or "then" (噉樣、噉就). Keep them distinct.
- **畀 and 俾** are both common. Dictionaries list both. Use 畀 consistently.
- **Never use Latin letters, digits or emoji as substitutes** for Cantonese characters (for example D for 啲, or 5 for 唔).
- **Code points and glyph shapes:** 《常用字字形表》 describes handwritten shapes. On screen, the font draws the glyph. Use the code points in Microsoft Terminology, and don't replace a character with a variant code point just to imitate a Hong Kong glyph shape (for example, don't change 說 U+8AAA into 説 U+8AAC). Within one product, use one form of each character consistently. For example, prefer 裏, the form in 《常用字字形表》, unless Microsoft Terminology for the product uses 裡, and don't mix the two.
- **Characters outside the Basic Multilingual Plane:** some Hong Kong words are written with CJK Extension B characters, for example 𨋢 (lift) or 𠝹 (to cut). They may not display in every font or input field. Use an alternative (升降機; 剪、切) unless the product requires the character and its rendering has been verified.
- **Vulgar characters:** HKSCS includes some vulgar Cantonese characters. Never use them, or homophone substitutes for them.

#### 4.1.6 Conjunctions

In Rune's en-US source voice, use of conjunctions is another way to help convey a conversational tone. Starting a sentence with a conjunction can be used to convey an informal tone and style.

For Cantonese, it is the same as for en-US. Depending on the choice of conjunctions, tones can be changed from formal to conversational. For example, 如果 sounds more conversational than 倘若, and 不過 more conversational than 但是. Cantonese also distinguishes "or" in statements (或者) from "or" in questions (定係).

| English source | Old use (Standard Written Chinese) | New use (Cantonese) | Comment |
|---|---|---|---|
| and (between nouns) | 和、與、及 | 同 | Use 、 between items and 同 before the last item: Word、Excel 同 PowerPoint |
| and (between clauses) | 並且、而且 | 同埋、仲 | 開啟檔案，同埋分享畀同事。 |
| or (in a statement) | 或、或是 | 或者 | 你可以用電郵或者短訊收驗證碼。 |
| or (in a question) | 還是 | 定係 | 你想儲存定係捨棄變更？ |
| but | 但是 | 不過、但係 | |
| if | 倘若、若 | 如果 | |
| then | 然後 | 然後、跟住 | |
| also | 也、亦 | 都、亦都 | |
| either … or | 要麼…要麼 | 一係…一係 | 一係而家重新啟動，一係遲啲再裝。 |
| even if | 即使 | 就算 | |

| English source text | Old use | New use |
|---|---|---|
| If you need to convert the database, do one of the following: | 倘若需要轉換資料庫，請執行下列其中一個動作： | 如果要轉換資料庫，請做以下其中一樣： |

In some cases, prepositions and conjunctions need to be translated with verbs in Cantonese to reflect the real meaning.

| en-US source text | Cantonese wrong translation | Cantonese correct translation |
|---|---|---|
| Create modules from this template | 由呢個範本建立模組 | 用呢個範本建立模組 |
| Add to network | 添加至網絡 | 加入網絡 |

#### 4.1.7 Contractions

In Rune's en-US source voice, the use of contractions helps to convey a conversational tone and they are used whenever possible. Cantonese has no apostrophe contractions, but it does have fused and short everyday forms. Use them where they're natural and unambiguous.

| English source text | Cantonese long form | Cantonese contracted form |
|---|---|---|
| What is …? | 乜嘢係…？ | 咩係…？ |
| How do I …? | 我應該點樣…？ | 點樣…？ / 點…？ |
| Is it …? / Do you …? | 係唔係… | 係咪… |
| in a nutshell | 總括嚟講 | 總之 |
| but | 但係 | 但 |
| don't need to | 唔需要 | 唔使 |
| not yet | 仲未有 | 未 |

咪 also works as a contracted "don't" (咪郁, "don't move"), but it's very colloquial and has other meanings. Use 唔好 for "don't" in UI text.

#### 4.1.8 Font localization

**Dealing with bold and italic style**

- Bold and italic style should be avoided for Chinese characters. For example, italic style should be removed for localized book names, and 《》 must be used to quote the book name:

  Eng: For more information, see *Office 365 Migration Guide*.  
  Wrong: 想知多啲，請參閱 *《Office 365 遷移指南》*。  
  Correct: 想知多啲，請參閱《Office 365 遷移指南》。

  Exception: bold style for headings should be kept as-is.

| Source | Cantonese | Notes |
|---|---|---|
| **Heading 1**<br>Paragraph text paragraph text<br>**Heading 2**<br>Paragraph text paragraph text | **標題 1**<br>段落文字段落文字<br>**標題 2**<br>段落文字段落文字 | Bold headings should be kept as-is. Don't add quotation marks. |

- Bold style for emphasis in strings can be kept as-is if it renders clearly. Don't replace it with 「」.
- Bold style for user input should be kept as-is. Add a half-width space between the input and the surrounding Chinese text.

  Eng: Type **a:\setup**  
  Wrong: 輸入**a:\setup**  
  Correct: 輸入 **a:\setup**

- Italic style for placeholders should be replaced with bold style.

  Eng: Type *password*  
  Wrong: 輸入*密碼*  
  Correct: 輸入**密碼**

**UI terms**

When localizing UI terms within software messages or descriptions, enclose UI terms with Chinese corner quotation marks (「」).

As for UI terms in documentation and online help, move the UI out of the `<bold>`, `<italic>` or `<ui>` tags, and enclose it with 「」. If a project requires UI strings to stay inside the tags (for example, to match locked translation memory segments), keep them inside and put 「」 outside the tag pair: `「<ui>編輯</ui>」`.

Examples:

| Source | Cantonese | Notes |
|---|---|---|
| `On the toolbar, click <ui>Edit</ui>, and then click <ui>Replace</ui>.` | `喺工具列度，撳「編輯」<ui></ui>，再撳「取代」<ui></ui>。` | See the position of the UI entries and the tags. |
| `On the toolbar, click <bold>Edit</bold>, and then click <bold>Replace</bold>.` | `喺工具列度，撳「編輯」<bold></bold>，再撳「取代」<bold></bold>。` | See the position of the UI entries and the tags. |
| `Press the <bold>Enter</bold> key.` | `撳 Enter<bold></bold> 鍵。` | When the content within bold tags refers to physical keys on the keyboard or other devices, move it out of the bold tags and add no quotation marks. |

Exception: placeholders in UI that will be replaced at runtime by actual text or user input. Replace italic with bold as described above, and keep the placeholder inside the UI quotation:

Eng: If your server is located, the *Log on to <YourServerName>* page is displayed.  
Correct: 如果搵到你部伺服器，就會顯示「登入 **<伺服器名稱>**」頁面。

**Book, guide and chapter titles**

Sometimes the italic font style indicates a book name, a manual name, an online guide, a magazine name, a newspaper name, a movie name, a TV program name, a poem title, or a song name in source files. Use book title marks 《》 for these titles and remove the italic font style. Use 〈〉 for chapter, section and article titles.

| Source text | Cantonese text (+) | Notes |
|---|---|---|
| For more detailed information about how to set up, onboard, or move to Intune, see the *Intune setup deployment guide*. | 想詳細了解點樣設定、加入或者轉用 Intune，請參閱《Intune 設定部署指南》。 | Use book title marks 《》 for the guide title. |
| `For more detailed information about how to set up, onboard, or move to Intune, see the <a href="https://learn.microsoft.com/en-us/mem/intune/fundamentals/deployment-guide-intune-setup">Intune setup deployment guide</a>.` | `想詳細了解點樣設定、加入或者轉用 Intune，請參閱《<a href="https://learn.microsoft.com/zh-hk/mem/intune/fundamentals/deployment-guide-intune-setup">Intune 設定部署指南</a>》。` | If the title takes a hyperlink, put 《》 outside the hyperlink. If tags mark the hyperlink, put 《》 outside the tags. |

**Font strings in string table or HTML/XML**

- If you're instructed to use a specific font in translation, follow the instructions.
- If the resource ID doesn't contain "font-family" (or "fontfamily") and there is only one font in the source string, replace it with Microsoft JhengHei UI. For example, Segoe UI => Microsoft JhengHei UI.
  Exception: Segoe UI Light and Segoe UI Semilight => Microsoft JhengHei UI Light.
- If the resource ID contains "font-family" (or "fontfamily") or two or more fonts are used in the source string, add Microsoft JhengHei UI, Microsoft JhengHei, MingLiU_HKSCS, MingLiU_HKSCS-ExtB in front of the English fonts and leave the English fonts unchanged. For example, Segoe UI, Verdana, Tahoma, Arial => Microsoft JhengHei UI, Microsoft JhengHei, MingLiU_HKSCS, MingLiU_HKSCS-ExtB, Segoe UI, Verdana, Tahoma, Arial.
- Microsoft JhengHei draws Taiwan-standard glyph shapes, so some characters look different from 《常用字字形表》. That's expected; don't change code points to compensate (see [4.1.5](#415-cantonese-characters-orthography)). In current Windows, MingLiU_HKSCS-ExtB is installed by default and covers Extension B characters, while MingLiU_HKSCS is part of the optional Chinese (Traditional) Supplemental Fonts, so keep both in the list.
- Web or cross-platform content that defines its own font stack may put a font with Hong Kong glyph shapes first (for example Noto Sans HK or PingFang HK) if the product's design team approves.
- Replace console fonts (Consolas, Lucida Console) with MingLiU_HKSCS, unless the product specifies otherwise.
- For an updated string, keep the font unchanged unless you're correcting a font name.

Font size strings:

| Source | Target |
|---|---|
| Equal to or less than 8 (pt.) | 9pt |
| Equal to or greater than 9 | Source (no change) |

#### 4.1.9 Localizing colloquialism, idioms, and metaphors

Rune's voice allows for the use of culture-centric colloquialisms, idioms and metaphors (collectively referred to as "colloquialism").

Choose from the following options to express the intent of the source text appropriately.

- Do not attempt to replace the source colloquialism with a Cantonese colloquialism that fits the same meaning of the particular context unless it is a perfect and natural fit for that context.
- Translate the intended meaning of the colloquialism in the source text (as opposed to literally translating the original colloquialism in the source text), but only if the colloquialism's meaning is an integral part of the text that can't be omitted.
- If the colloquialism can be omitted without affecting the meaning of the text, omit it.

**Samples of acceptable Cantonese colloquialisms**

- 搞掂 (done; sorted out)
- 話咁快 (in no time)
- 一次過 (all at once; in one go)
- 慳時間、慳位 (to save time; to save space)
- 好用 (handy; easy to use)
- 啱晒 (just right; a perfect fit)
- 輕輕鬆鬆 (easily; effortlessly)
- 度身訂造 (tailor-made)
- 事半功倍 (to yield twice the result with half the effort)

**Samples of acceptable Cantonese colloquialisms with specific context**

- 打機 (to play video games): gaming content only
- 升呢 (to level up): gaming and marketing content only
- 新手 (novice): for example, the first level of a game

**Samples of unacceptable Cantonese colloquialisms, slang and internet terms**

- hea (to idle; to slack off)
- 好 chur (exhausting; overloaded with work)
- 收皮 (to shut up; to give up; rude)
- on9 (stupid; derived from a vulgar expression)
- 黐線 (crazy; stigmatizes mental illness)
- 屈機 (overpowered; cheating; gaming slang)
- 是但 (whatever; sounds dismissive)
- 扮嘢 (showing off; pretentious)

**Code-mixing (中英夾雜)**

Spoken Hong Kong Cantonese often mixes in English words (check 吓, send 咗, book 位). Don't introduce English words that the source didn't need. Use the established Chinese term, which is clearer in writing and easier for screen readers.

| Avoid (code-mixed) | Use | Comment |
|---|---|---|
| check 吓你嘅設定 | 檢查一下你嘅設定 | |
| 已經 send 咗畀你 | 已經傳送畀你 | For email, 已經寄咗畀你 is also natural. |
| book 定時間 | 預約時間 | |
| cancel 個訂閱 | 取消訂閱 | |
| cap 圖 | 截圖 | Follow the approved term for the screenshot feature. |
| upgrade 你部電腦 | 升級你部電腦 | |

Established phonetic loanwords written in Chinese characters are fine where the meaning fits, for example 巴士 (bus), 的士 (taxi), 菲林 (film), 朱古力 (chocolate) and 芝士 (cheese). Don't use them for technical concepts that have approved terms: an HTTP cookie is Cookie, not 曲奇.

#### 4.1.10 Modifiers

In Cantonese localized text, you often need to translate modifiers into a different part of speech, for example, as a verb, a subject complement, an adverb or a purpose clause, for better readability. Cantonese often expresses purpose with a following clause introduced by 等 ("so that"), and some adverbs follow the verb (多啲、少啲、先).

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| Split forms for fast browsing of data | (-) 快速瀏覽資料嘅分割表單 | (+) 方便快速瀏覽資料嘅分割表單 | "for fast browsing of data" should be adapted for readability. |
| Setup is optimizing your system for better performance. | (-) 安裝程式而家優化緊系統，為咗更好嘅效能。 | (+) 安裝程式而家優化緊系統，等效能更好。 | The purpose clause with 等 is more natural than a "for" phrase. |
| For more effective troubleshooting, use this error message. | (-) 為咗更有效率嘅疑難排解，請使用呢個錯誤訊息。 | (+) 想疑難排解更有效率，請用呢個錯誤訊息。 | "more effective troubleshooting" becomes "to troubleshoot more effectively." |
| You can learn more in Settings. | (-) 你可以喺「設定」度了解更多。 | (+) 你可以喺「設定」度了解多啲。 | In Cantonese sentences, 多啲 ("more") follows the verb. Keep 了解更多 for link and button labels. |

Also pay special attention when it comes to translating relative clauses. In Cantonese, the modified element always follows the modifier, no matter what kind of modifier it is and how long the modifier is. However, readers might get lost when the modifier is too long. Cantonese also allows a classifier to work as a relative marker (你啱啱下載嗰個檔案, "the file you just downloaded"). In UI text, prefer 嘅 for clarity.

With this in mind, avoid literal word-for-word translation or run-on sentences with stacked modifiers. The goal is to make the translated text sound natural.

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| Creating a new instance may allow an adversary to bypass firewall rules and permissions that exist on instances currently residing within an account. | (-) 建立新執行個體可能會令攻擊者繞過防火牆規則同權限，係帳戶入面現有執行個體上面存在嘅。 | (+) 建立新執行個體，可能會令攻擊者繞過帳戶入面現有執行個體上嘅防火牆規則同權限。 | When translating strings that consist of relative clauses, do not simply use a comma to separate the modified and the modifier. |
| The Chart Web Part is a Web Part that can be created and added to a SharePoint site to enable users to view performance and other types of information at a glance. | (-) 圖表網頁組件係一個可以被建立同新增到 SharePoint 網站嘅網頁組件，令用戶可以對效能同其他類型嘅資訊一目了然。 | (+) 你可以建立圖表網頁組件，再加入 SharePoint 網站，等用戶一眼睇晒效能同其他資料。 | Avoid word-for-word translation and the passive voice. |

#### 4.1.11 Nouns

Cantonese nouns have no inflection and don't distinguish singular and plural. Use these tools instead:

- **Classifiers (量詞):** a number or demonstrative needs a classifier before the noun (3 個檔案, 呢部電腦). Choose the specific classifier; don't default to 個 when a more specific one is natural.
- **啲:** marks plural or uncountable nouns. 啲檔案 means "the files"; 一啲檔案 means "some files."
- **哋:** attaches only to pronouns (我哋, 你哋, 佢哋). Don't attach 哋 or 們 to nouns (用戶哋, 用戶們); use 各位用戶 or 啲用戶.

Common classifiers:

| Classifier | Jyutping | Used with | Example |
|---|---|---|---|
| 個 | go3 | general use; files, accounts, apps, folders, settings | 3 個檔案、呢個帳戶 |
| 部 | bou6 | computers, phones, devices, machines | 你部電腦、兩部手機 |
| 張 | zoeng1 | photos, pictures, cards, tickets | 一張相、張信用卡 |
| 份 | fan6 | documents, reports, copies | 呢份文件 |
| 封 | fung1 | emails, letters | 3 封新電郵 |
| 條 | tiu4 | messages, links, videos, records, questions | 5 條訊息、條連結、3 條記錄 |
| 段 | dyun6 | passages of text, clips | 一段文字 |
| 首 | sau2 | songs | 10 首歌 |
| 位 | wai2 | people (polite) | 兩位用戶 |
| 間 | gaan1 | companies, shops, rooms | 3 間公司 |
| 頁 | jip6 | pages | 第 2 頁 |

#### 4.1.12 Numbers

This topic includes guidelines on when to use numerals (symbols that represent a number, for example 1, 2, 3, 234) and when to spell out numbers (one, two, three, two hundred and thirty-four), and other aspects for the particular language.

- When a numeral is used with measurement units, it should be written in numerals.
- When used in a data format, like DD/MM/YYYY, it should be written in numerals.
- When used in an equation or function, it should be written in numerals.
- In other cases, if a numeral is used in the source, use a numeral in the target. If the number is spelled out in the source, usually use Chinese characters.

Cantonese-specific rules:

- Use 兩 (not 二) before a classifier: 兩個檔案, 兩部電腦. Use 二 in compound numbers and ordinals: 二十二, 第二.
- Don't use the spoken contractions 廿 (20), 卅 (30) or 卌 (40) in written content. They're natural in voiceover.
- Use % in UI. The Cantonese unit 成 (1 成 = 10%, for example 八成) is fine in conversational marketing copy only.
- Use the comma as the thousands separator and the period as the decimal point: 1,280.50. In running text, use 萬 and 億 for large round numbers: 1,000 萬, 3 億.
- Write Hong Kong dollar amounts as HK$1,280.50. Use 港元 in formal text. Don't use the colloquial units 蚊, 毫 and 仙 in UI.
- Write Hong Kong phone numbers with a space after the fourth digit: 2345 6789, +852 2345 6789.

**Dates and times**

| Item | Format | Example |
|---|---|---|
| Long date | YYYY年M月D日 | 2026年12月11日 |
| Short date | D/M/YYYY (day first) | 11/12/2026 |
| Day of the week | 星期 + number or 日 | 星期五 |
| Time | 上午 / 下午 + h:mm, or 24-hour HH:mm | 下午3:30、15:30 |

In conversational content, 12月11號 (with 號) and 禮拜五 are acceptable. Spoken Cantonese counts minutes in fives on the clock face (3點3 = 3:15), but this isn't clear in writing. Write 3點15分 or 3:15 instead, and 3點半 for 3:30.

The measure words used with numbers depend on the following noun. Don't always use the general 個. Use the specific classifier to improve readability (see [4.1.11 Nouns](#4111-nouns)).

| English | Preferred target | Avoid |
|---|---|---|
| 2 researchers | 兩位研究人員 | 2 個研究人員 |
| 3 emails | 3 封電郵 | 3 個電郵 |

#### 4.1.13 Prepositions

Be aware of proper preposition use in translations. Many translators, influenced by the English language, omit them or change the word order. Cantonese prepositions (coverbs) differ from Standard Written Chinese ones: 喺 (at, in), 由 (from), 去 / 到 (to), 同 (with, and), 畀 (for, to, by), 幫 (for, on behalf of), 用 (with, using), 對 (towards).

In Rune's voice, use of prepositions is another way to help convey a casual or conversational tone. Starting or ending a sentence with a preposition is acceptable practice in conveying this voice.

Pay attention to the correct use of the preposition in translations. Based on the context, the same preposition should be translated differently. For example, "for" is not always 為, and "on" is not always 上面.

| US expression | Cantonese expression | Comment |
|---|---|---|
| Storage Expansion Card for Xbox Series X\|S | Xbox Series X\|S 專用儲存擴充卡 | "for" is translated as 專用 (or 適用於…嘅). |
| For external users, please contact your system administrator. | 如果你係外部用戶，請聯絡你嘅系統管理員。 | "for" is translated as 如果你係. |
| Sign in with your Microsoft account. | 用你嘅 Microsoft 帳戶登入。 | "with" is translated as 用. |
| Saved to OneDrive | 已經儲存喺 OneDrive | "to/in" is translated as 喺, not 在 or 至. |
| We'll activate Windows for you. | 我哋會幫你啟用 Windows。 | "for you" is translated as 幫你. |

#### 4.1.14 Pronouns

In general, you do not have to translate every pronoun into Cantonese. As long as the meaning is not affected, omit the pronouns for fluent flow of the text.

- Use 你 for "you," never 您. See [2.1 Choices that reflect Rune voice](#21-choices-that-reflect-rune-voice).
- Use 我哋 for "we" when Rune or the project team speaks to the user.
- 佢 can refer to things as well as people. Avoid using it for things when it could be ambiguous; repeat the noun or omit the pronoun. Don't use the Standard Written Chinese 它.

Example:

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| Add a page to My Content on your My Site. | (-) 將網頁加入你嘅「我的網站」上面嘅「我的內容」。 | (+) 將網頁加入「我的網站」入面嘅「我的內容」。 | Omit "your" for fluency. |
| This document describes a number of the new features, and gives details about scenarios in which they may be useful. | (-) 呢份文件會講解一啲新功能，同埋詳細說明佢哋可能好有用嘅情況。 | (+) 呢份文件會講解一啲新功能，同埋詳細說明適合用呢啲功能嘅情況。 | For clarity, repeat the noun in place of the pronoun. |

#### 4.1.15 Punctuation

Cantonese content follows Hong Kong punctuation practice, which uses full-width Chinese punctuation, corner quotation marks (「」『』) and book title marks (《》〈〉). In Cantonese, there are two sets of conventions for localization of Software and Documentation.

Refer to the following tables and use the correct set of punctuation: half-width punctuation or full-width punctuation.

For Software, the convention is as follows:

| Half-width | Full-width |
|---|---|
| ( ) | ，。、 |
| [ ] | ：；？！ |
| / \ - | 「」『』 |
| … (single ellipsis character) | 《》〈〉 |

For Documentation, the convention is as follows:

| Half-width | Full-width |
|---|---|
| ( ) (when the content is only Latin letters or numbers) | ，。、 |
| [ ] | ：；？！ |
| / \ - | 「」『』 |
| | 《》〈〉 |
| | （） (when the content includes Chinese) |
| | …… |

Unlike some other Chinese locales, Cantonese uses full-width colons, question marks and exclamation marks in software as well as in documentation. If an existing product has a documented engineering requirement for half-width marks, follow that requirement.

Detailed usage for some of these punctuation marks can be found in the following sections.

##### Comma

The Chinese comma (，) is used in both software and document localization. Note that a comma is used when enumerating several items in English, while the pause symbol (、) is used in Cantonese. Use 同 before the last item instead of 、.

Example:

| English text | Cantonese text (+) | Comment |
|---|---|---|
| Get the latest versions of your favorite apps like Word, Excel, and PowerPoint, plus 1 TB of OneDrive cloud storage. | 用到最新版本嘅 Word、Excel 同 PowerPoint 等常用應用程式，仲有 1 TB OneDrive 雲端儲存空間。 | Note that the pause symbol (、) is used between the parallel elements "Word" and "Excel," and 同 comes before the last element. |
| Content must be of type "empty", "eltOnly", "textOnly" or "mixed". | 內容一定要係 "empty", "eltOnly", "textOnly" 或者 "mixed" 類型。 | English commas are kept if most of the elements in a string are not localizable. Use English punctuation when the terms on both sides of it are unlocalized English. Use Chinese punctuation next to Chinese text. |
| Microsoft, Windows, Outlook, PowerPoint, Azure, and Xbox Game Pass are either registered trademarks or trademarks of Microsoft Corporation in the United States and/or other countries. | Microsoft, Windows, Outlook, PowerPoint, Azure 及 Xbox Game Pass 是 Microsoft Corporation 在美國及/或其他國家/地區的註冊商標或商標。 | Keep the English commas as is in this context. This is legal text, so it's written in Standard Written Chinese. See [2.1.2 Register: written Cantonese](#212-register-written-cantonese). |

##### Colon

Use the full-width colon (：) in both software and document localization. There is no space between the colon and the following characters.

Example:

| English text | Cantonese text | Comment |
|---|---|---|
| Invalid argument: %1 | 無效嘅引數：%1 | Software localization. |
| Error: "%2" | 錯誤：「%2」 | Software localization. The placeholder is enclosed in Chinese quotation marks because it sits in Chinese text. |
| To activate the product, follow these steps: | 要啟用產品，請跟以下步驟： | Document localization. |

Keep half-width colons in code, command lines, URLs, times (15:30) and strings that aren't localized.

##### Dashes and hyphens

Three different dash characters are used in English:

**(1) Hyphen**

The hyphen is used to divide words between syllables, to link parts of a compound word, and to connect the parts of an inverted or imperative verb form. Keep it in unlocalized English words and in codes, for example Wi-Fi and model numbers.

**(2) En dash**

The en dash (–) is used as a minus sign, usually with spaces before and after. In Cantonese, keep it the same as English.

The en dash is also used in number ranges, such as those specifying page numbers. No spaces are used around the en dash in this case. In Cantonese, proceed as follows:

| English text | Cantonese text | Comment |
|---|---|---|
| 500–1000 | 500–1000 | When the strings contain only numbers, keep it as is. Mostly seen in software localization. |
| Persistence performance has increased by a factor of 2.5–3.0. | 持續性效能提升咗 2.5 至 3.0 倍。 | In sentences, use 至 (or 到 in conversational copy) in place of the en dash for better flow of the text. |

Don't use the tilde (~) for ranges or approximations. Screen readers may read it aloud as "tilde." Write 大約 for "about."

**(3) Em dash**

The em dash (—) is used to emphasize an isolated element or introduce an element that is not essential to the meaning conveyed by the sentence. In Cantonese, it should not be used, as it looks the same as the Chinese character for "one" (一). Oftentimes, there is no need for such punctuation if you rephrase. If punctuation is needed, you may want to use parentheses, a colon or a comma to emphasize the element, or start a new sentence.

##### Ellipses (suspension points)

- In software, use the single ellipsis character (…, U+2026) for progress messages and truncated text, with no space before it: 上載緊…
- In documentation, use two ellipsis characters (……) to mark omitted text in a quotation.
- If a UI name containing an ellipsis appears in a descriptive string or procedural steps, omit the ellipsis.
- In menu commands and buttons whose source uses three periods (...) to show that a dialog box opens, keep the source characters. See [5.7.3 Keyboard shortcuts](#573-keyboard-shortcuts).
- In this guide's tables, a leading or trailing … only shows that the example is part of a longer string.

| English text | Cantonese text | Comment |
|---|---|---|
| Uploading… | 上載緊… | Software localization. |
| Click "About..." for more information. | 想知多啲，請撳「關於」。 | "About..." is a UI name. When it's enclosed in 「」 in a sentence, the ellipsis is omitted. |

##### Period

The Chinese period (。) is used in both software and document localization.

| English text | Cantonese text | Comment |
|---|---|---|
| Double-click the template that you want. | 撳兩下你想用嘅範本。 | The Chinese period (。) is used. |
| Wizard mode. (Default if no other parameters are specified.) | 精靈模式 (冇指定其他參數嗰陣係預設值)。 | Software localization, so half-width parentheses are used. When a full sentence is followed by text enclosed in parentheses, remove the period before the opening parenthesis and put it after the closing one. |

Exceptions:

- The English period (.) is used in English abbreviations, trademarks, product names and company names, for example U.S.A. and Hitachi Ltd.
- The English period (.) is used as the decimal point and in file names, for example 123.45 and CONFIG.SYS.

Adhere to the following guidelines when determining whether to include a period at the end of a list or table entry:

- Don't add a period after labels and sentence fragments.
- Add a period after full sentences.
- If your translation is longer than the English text, or if you split your translation into several independent sentences, use common sense and insert a period if it improves readability.

##### Quotation marks

Use Chinese corner quotation marks (「」) as the primary quotation marks and 『』 for quotations within quotations. Don't use curly English quotation marks (“ ”) in Chinese text.

In US source strings, you may find software references surrounded by English quotation marks. English quotation marks are used when referring to UI entries, properties, reserved words, parameters, titles of manuals, chapters and sections, quoted passages, and so on. In Cantonese, follow these rules:

- **UI:** enclose UI names in 「」.

| English text | Cantonese text | Comment |
|---|---|---|
| Click "About" for more information. | 想知多啲，請撳「關於」。 | 「」 is used for UI terms in software and documentation. |
| Expecting "Person" item type. | 預期係「人員」項目類型。 | The quoted text includes Chinese, so 「」 is used. |
| Assembly "{0}" is not found. | 搵唔到組件「{0}」。 | Placeholders in Chinese text are enclosed in 「」. |

- **Properties, reserved words, parameters, code:** keep the English quotation marks, or the formatting of the source.

| English text | Cantonese text | Comment |
|---|---|---|
| Content must be of type "empty", "eltOnly", "textOnly" or "mixed". | 內容一定要係 "empty", "eltOnly", "textOnly" 或者 "mixed" 類型。 | Some of these items look the same as localizable ones. When in doubt, consult the English Help for the product. |
| A pass-by-value parameter is marked with the "out" parameter mode. | 傳值參數標記咗 "out" 參數模式。 | Keep a half-width space between English quotation marks and the Chinese text outside them. |

- **Titles of user guides, chapters and sections:** use 《》 for books, manuals and guides. Use 〈〉 for chapters, sections and articles.

| English text | Cantonese text | Comment |
|---|---|---|
| … see Chapter 12 in the *Microsoft Word for Windows User's Guide*. | …請參閱《Microsoft Word for Windows 用戶指南》第 12 章。 | 《》 for books, guides and manuals. |
| … see "Special Characters" in chapter 4, "Programming Fundamentals." | …請參閱第 4 章〈程式設計基礎〉入面嘅〈特殊字元〉一節。 | 〈〉 for chapters and sections. |

- **Quoted passages, new terms and emphasis:** use 「」.

| English text | Cantonese text | Comment |
|---|---|---|
| … look on the World Wide Web. The World Wide Web is … | …喺「萬維網」上面搵。萬維網係… | Used for new terms, or words that are capitalized to catch readers' attention. |

Nested quotation example: 請參閱第 1 章「如果執行 Setup 出問題，請參閱『診斷同解決問題』一章」嘅內容。

##### Question mark

Use the full-width question mark (？) in both software and document localization. There is no space between the question mark and the following characters.

| US English | Cantonese target | Comment |
|---|---|---|
| Are you missing an assembly reference? | 係咪漏咗組件參考？ | Software localization. Note the A-not-A question form (係咪). |
| What is the Microsoft Office Upload Center? Microsoft Office Upload Center now gives you a way to see the state of files you're uploading to a server, in one location. | 咩係 Microsoft Office 上載中心？Microsoft Office 上載中心而家畀你喺同一個地方，睇晒上載緊去伺服器嘅檔案狀態。 | Document localization. No space between the question mark and the following characters. |

##### Exclamation mark

Use the full-width exclamation mark (！) in both software and document localization. There is no space between the exclamation mark and the following characters. Use it sparingly: it suits celebrations, not errors.

| US English | Cantonese target | Comment |
|---|---|---|
| You're all set! | 搞掂晒！ | A celebratory message. |
| Assembly "{0}" is not found! Please go to Step 3. | 搵唔到組件「{0}」。請去第 3 步。 | In error messages, a period keeps the tone calm and helpful. |

##### Parentheses

**Software localization:** use half-width parentheses ( ). There is no space between the parentheses and the text inside them. Leave a half-width space between the parentheses and the text outside them, except next to full-width punctuation.

| US English | Cantonese target | Comment |
|---|---|---|
| My outgoing server (SMTP) requires authentication. | 我嘅外寄伺服器 (SMTP) 需要驗證。 | Half-width spaces outside the parentheses. |
| Cannot be a simple Type like string or Guid. | 唔可以係簡單 Type (例如 string 或者 Guid)。 | No space between the closing parenthesis and the full-width period. |

**Document localization:** use full-width parentheses （） if the text inside them includes Chinese characters. There is no space between full-width parentheses and the text outside them. Use half-width parentheses ( ) if the text inside them is only Latin letters or numbers, and leave a half-width space outside them.

| US English | Cantonese target | Comment |
|---|---|---|
| Create, edit, and share the files you saved to an Office cloud service such as OneDrive. | 建立、編輯同分享你儲存喺 Office 雲端服務（例如 OneDrive）嘅檔案。 | The text inside includes Chinese, so full-width parentheses are used, with no spaces. |
| Adds 3 and 2 (5). | 將 3 同 2 相加 (5)。 | The text inside is only a number, so half-width parentheses are used. |

##### Square brackets

Use half-width square brackets in software and document localization for code, configuration files, command syntax and optional arguments. Don't use square brackets for UI names; use 「」.

Example:

```
使用 [common] 區段嘅方法：
[menu]
menuitem=Steve
menuitem=Lisa
[common]
dos=high…
DEVICE=C:\DOS\HIMEM.SYS [Y,N]?
```

Note: when nested parentheses are needed, square brackets are used as a substitute for the inner pair of parentheses within the outer pair. Example: （唔可以係簡單 Type [例如 string 或者 Guid]）

##### Slash

**Forward slash** `/`

Use the half-width forward slash in software and document localization. There are usually no spaces before or after a forward slash.

Use a forward slash when it:

1. Denotes (often mutually exclusive) alternatives. For example, 顯示/隱藏.
2. Appears in the command line. For example, 喺命令提示字元輸入：a:setup/u
3. Indicates fractions. For example, 1 磅等於 1/72 吋。
4. Indicates short dates. Hong Kong short dates are day first: 11/12/2026 is 11 December 2026.

**Back slash** `\`

Use the half-width back slash in software and document localization. There are usually no spaces before or after a back slash. Use a back slash in path names. For example, `c:\fruit> cd\`

##### Interpunct

Use the interpunct (·, U+00B7) between the parts of a transliterated foreign name (比爾·蓋茨) and between a book title and a chapter title inside one pair of 《》. Don't mix it with ‧ (U+2027), ・ (U+30FB) or ． in the same product.

##### Book title marks 《》 and 〈〉

Use book title marks 《》 for the titles of books, online guides, manuals, magazines, newspapers, films, TV programs and laws (for example 《殘疾歧視條例》). Use 〈〉 for chapters, sections, articles, poems and songs. When a chapter title appears with the book title, nest them: 《用戶指南·安裝》 or 《用戶指南》〈安裝〉.

| US English | Cantonese target | Comment |
|---|---|---|
| For more detailed information about how to set up, onboard, or move to Intune, see the Intune setup deployment guide. | 想詳細了解點樣設定、加入或者轉用 Intune，請參閱《Intune 設定部署指南》。 | Use book title marks 《》 for the online guide title. |

#### 4.1.16 Sentence-final particles

Sentence-final particles (句末助詞) are a defining feature of Cantonese. They carry tone and attitude: friendliness, certainty, impatience, surprise or doubt. Used well, one particle makes a sentence sound human. Used carelessly, the same particle can sound pushy, sarcastic or unsure.

| Particle | Jyutping | Function | Use in | Example |
|---|---|---|---|---|
| 喇 | laa3 | new situation; completion | messages, onboarding | 搞掂喇。 你而家可以開始用喇。 |
| 啦 | laa1 | friendly suggestion or invitation | marketing, tips | 一齊試吓啦！ |
| 㗎 | gaa3 | explanation; reassurance | explanatory text | 呢個設定可以隨時改返㗎。 |
| 嘅 | ge3 | certainty (statement) | explanatory text, sparingly | 你嘅資料係安全嘅。 |
| 呀 | aa3 | softens a question or statement | Copilot and conversational responses | 你想由邊度開始呀？ |
| 囉 | lo1 / lo3 | obviousness; resignation | avoid | Can sound dismissive. |
| 喎 | wo3 / wo5 | reported speech; sudden realization | avoid | Can sound surprised or reproachful. |
| 啩 | gwaa3 | uncertainty ("probably") | avoid | Makes the product sound unsure. |
| 咩 | me1 | surprised or rhetorical question | avoid in neutral questions | Use the A-not-A form instead. |
| 吖嘛 | aa1 maa3 | "obviously" | avoid | Can sound condescending. |
| 嗎 | maa3 | yes/no question in Standard Written Chinese | avoid | Use the A-not-A form instead (要唔要、係咪、有冇). |

Rules:

- Don't use sentence-final particles in UI labels, error codes, legal text or keyboard shortcuts.
- Use at most one particle per sentence, and don't put particles on several sentences in a row.
- Don't use 啦 in error messages or instructions where it could sound impatient (快啲啦).
- 喇 (laa3) and 嘞 (laak3) overlap in function. Use 喇 consistently.
- Choose the particle for the attitude you want, not to make a sentence "sound Cantonese." A sentence without a particle is often the best option.

#### 4.1.17 Sentence fragments

In Rune's voice, use of sentence fragments helps convey a conversational tone. They are used whenever possible, as they are short and to the point.

For Cantonese, sentence fragments can also be used to convey a friendly and conversational tone, making the translation short and straight to the point.

| US English source text | Cantonese long form | Cantonese sentence fragment |
|---|---|---|
| Use the following steps: | 請按照以下嘅步驟去做： | 步驟如下： |
| See the picture below: | 請參閱下面嗰幅圖： | 睇下圖： |
| If you want to continue, please click... | 如果你想繼續落去，請撳… | 要繼續，請撳… |

#### 4.1.18 Singular and plural

If a generic English word is to be kept untranslated, remove the plural "s" and capitalize the first letter of the word.

Example:

| English text | Cantonese text | Comment |
|---|---|---|
| Select one or more cookies | 揀一個或者多個 Cookie | Remove the plural "s" and capitalize the first letter of the word. |

To show plurality in Cantonese, use a number with a classifier, 啲, or 各位 for people. See [4.1.11 Nouns](#4111-nouns).

#### 4.1.19 Spacing

Spacing is an important consideration when localizing strings into Cantonese.

The following general rules are applied:

- **Half-width space between Chinese characters and English letters or numbers**

| English | Translated text | Comment |
|---|---|---|
| Serializers could not deal with unknown xsi:type information. | Incorrect: 序列化程式處理唔到不明嘅xsi:type資訊。<br>Correct: 序列化程式處理唔到不明嘅 xsi:type 資訊。 | Space needed between Chinese characters and English letters. |
| 3 files selected | Incorrect: 揀咗3個檔案<br>Correct: 揀咗 3 個檔案 | Space needed between Chinese characters and Arabic digits. |

Exception: dates and times in locale formats don't take spaces (2026年12月11日, 下午3:30). Don't add a space between a number and %, or between HK$ and the amount (50%, HK$100). Add a space between a number and a unit written in Latin letters (1 TB, 5 GB).

- **Half-width space between Chinese characters and half-width punctuation: ( ), [ ], " "**

| English | Translated text |
|---|---|
| If you are using a third party (non-Windows) firewall, you must manually configure the firewall for the caching features to work properly. | Incorrect: 如果你用緊第三方(非 Windows)防火牆，就要手動設定防火牆，快取功能先可以正常運作。<br>Correct: 如果你用緊第三方 (非 Windows) 防火牆，就要手動設定防火牆，快取功能先可以正常運作。 |

- **No space needed around Chinese full-width punctuation marks**

| English | Translated text | Comment |
|---|---|---|
| To identify yourself, please enter your extension or full phone number followed by pound (#). | 為咗確認你嘅身份，請輸入你嘅內線號碼或者完整電話號碼，最後撳井字鍵 (#)。 | No space needed next to full-width punctuation. |

- **Placeholders:** if the placeholder will be replaced by a number or an English string, leave a half-width space between it and Chinese text (%d 個檔案). If it will be replaced by a localized Chinese string, don't add a space (撳「完成」離開[Wizard]). If you're not sure what will replace the placeholder, don't add a space.

#### 4.1.20 Syntax

Syntax and register differ between Cantonese, English and Standard Written Chinese in the following ways:

**Difference #1: Passive voice.** Passive voice is used very frequently in English sentences. In Cantonese, it is avoided. The Cantonese passive marker 畀 needs an agent (畀人, 畀系統) and often implies that something bad happened to the subject, so an English passive translated with 畀 can sound like a complaint. 被 is Standard Written Chinese and isn't used in Cantonese sentences. Rephrase in the active voice, with an explicit subject if needed.

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| The file is saved automatically. | (-) 檔案會被自動儲存。<br>(-) 檔案會畀系統自動儲存。 | (+) 系統會自動儲存檔案。<br>(+) 檔案會自動儲存。 | 被 is Standard Written Chinese; 畀系統 sounds adversative. |
| A work item, also called a task, is an activity that is assigned to and must be executed by an actor. | (-) 工作項目，亦都被稱為工作，係一個被指派畀執行者嘅活動，而且必須被執行者執行。 | (+) 工作項目又叫工作，係指派畀執行者嘅活動，一定要由執行者完成。 | |

**Difference #2: Questions.** Cantonese forms yes/no questions with the A-not-A pattern (要唔要、係唔係 / 係咪、有冇、可唔可以), not with 嗎. For alternatives, use 定係.

| English | Less fluent translation | Correction |
|---|---|---|
| Do you want to save changes to %1? | (-) 你要儲存對 %1 嘅變更嗎？ | (+) 要唔要儲存對 %1 嘅變更？ |
| Is this your account? | (-) 這是你的帳戶嗎？ | (+) 呢個係咪你嘅帳戶？ |
| Do you want to keep or discard the changes? | (-) 你要保留或捨棄變更？ | (+) 你想保留定係捨棄變更？ |

**Difference #3: Word order.** Watch for these Cantonese patterns:

- Double objects: with 畀 ("give"), Cantonese can put the thing before the person (畀本書我). With placeholders, this order becomes ambiguous. Use 將 X V 畀 Y instead.
- Post-verbal adverbs: 先 ("first"), 多啲 ("more"), 少啲 ("less") and 添 ("as well") can follow the verb (登入先、了解多啲). In UI messages, the pre-verbal 先 (請先登入) is clearer; post-verbal forms suit conversational copy.

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| Send %1 to %2 | (-) 傳送畀 %2 %1 | (+) 將 %1 傳送畀 %2 | Placeholders stay clearly separated. |
| Sign in first to continue. | (-) 登入先，先可以繼續。 | (+) 請先登入，再繼續。 | Avoid repeating 先 in two senses. |

**Difference #4: Missing subjects.** Avoid starting a sentence with 會… when the subject that performs the action is unclear.

| English | Less fluent translation | Correction | Comment |
|---|---|---|---|
| The file is saved automatically. | (-) 會自動儲存檔案。 | (+) 系統會自動儲存檔案。 | Though constructed in the active voice, the original translation is vague because the subject that performs the "save" action is missing. |

#### 4.1.21 Verbs

In Rune's US English source voice, verb tense helps to convey clarity. Simple tenses are used. The easiest tense to understand is the simple present, like we use in this guide. Avoid future tense unless you are describing something that will really happen in the future and the simple present tense is inapplicable. Use simple past tense when you describe events that have already happened.

Cantonese has no tense. It marks aspect with particles that follow the verb. Use them precisely:

| Aspect marker | Jyutping | Meaning | Example |
|---|---|---|---|
| 緊 | gan2 | in progress | 上載緊… |
| 咗 | zo2 | completed | 已經安裝咗更新 |
| 過 | gwo3 | experienced; done before | 你之前登入過呢部電腦 |
| 住 | zyu6 | continuing state; for now | 暫時保留住呢個設定 |
| 晒 | saai3 | all; completely | 更新晒、準備好晒 |
| 埋 | maai4 | finish off; include the rest | 做埋最後一步 |
| 返 | faan1 | back; restore | 開返藍牙 |
| 吓 | haa5 | a little; try | 試吓、睇吓 |

For the future, use 會 (我哋會幫你啟用 Windows). Avoid the formal 將會. For "about to," use 就嚟 or 就快.

Continuous operations are usually expressed in English with a gerund, which should be translated into Cantonese with the pattern V緊…

Example:

| English | Preferred translation | Please avoid... | Comment |
|---|---|---|---|
| Uploading… | (+) 上載緊… | (-) 正在上載… / 上載中… | 正在 is Standard Written Chinese. V中 is common in Hong Kong UI, but V緊 is the natural Cantonese form. |
| Saving text file… | (+) 儲存緊文字檔… | (-) 儲存文字檔中… | |
| Completing installation… | (+) 就快完成安裝… | (-) 完成緊安裝… | "Completing" means the process is nearly done, so use 就快. |
| The updates are installed. | (+) 已經裝好更新。 | (-) 已安裝更新。 | V好 ("done properly") is natural for completed setup tasks. |

In English, the titles for chapters usually begin with phrases such as "Working with …" or "Using …". Do not apply the pattern V緊 to these titles, as they have nothing to do with continuous operations.

| English | Correct translation | Incorrect translation |
|---|---|---|
| Using Paint | (+) 使用小畫家 | (-) 用緊小畫家 |
| Selecting and editing objects | (+) 揀選同編輯物件 | (-) 揀緊同編輯緊物件 |

For "can" and "can't," choose by meaning:

- Ability or permission: 可以 (你可以隨時更改). Know-how: 識 (如果你識用 PowerShell…).
- Can't, because something prevents it: V唔到 (刪除唔到檔案、連唔到網絡).
- Not allowed: 唔可以 (密碼唔可以留空).

## 5 Localization considerations

Localization means that the translated text needs to be adapted to the local language, customs and standards.

The language in Rune should have the "look and feel" of software originally written in Cantonese, using idiomatic syntax and terminology, while at the same time maintaining a high level of terminological consistency, so as to guarantee the maximum user experience and usability for our customers.

### 5.1 Accessibility

Accessibility options and programs are designed to make the computer usable by people with cognitive, hearing, physical, or visual disabilities.

Hardware and software components engage a flexible, customizable user interface, alternative input and output methods, and greater exposure of screen elements. Some accessible products and services may not be available in Cantonese-speaking markets, and Cantonese voices for text-to-speech may not be available on every platform. Double-check with the appropriate resources. Where a Cantonese voice is available, check how a screen reader reads Cantonese-specific characters (for example 嘅, 咗, 喺) in your strings.

General accessibility information can be found at https://www.microsoft.com/en-us/accessibility/.

### 5.2 Applications, products, and features

Application/product names are often trademarked or may be trademarked in the future and are therefore rarely translated. Occasionally, feature names are trademarked, too (for example IntelliSense™). Before translating any application, product, or feature name, verify that it is in fact translatable and not protected in any way. This information should be confirmed with the Rune maintainers.

Sometimes product names can be confused with general component names. For example, "Microsoft Message Queue" is a product name, so it should be left in English, but "message queue" (訊息佇列) in a general sense is a component name and should be translated. You can tell them apart by whether "Microsoft" precedes the name, or from the context.

Product names are also often confused with applets or built-in component names. For example, "Microsoft Notepad" (Microsoft 記事本) is not a separate product but one of the built-in components in Windows. So it can be localized.

There are some cases where product names are translated in unavoidable circumstances. Such examples are packages, marketing materials and press releases.

**Version numbers**

Version numbers always contain a period (for example Version 4.2). Note the following punctuation examples of "Version x.x":

| US English | Cantonese target |
|---|---|
| Version 4.2 (label) | 版本 4.2 |
| … in version 4.2 (running text) | …喺 4.2 版 |

Version numbers are usually also a part of version strings, but technically they are not the same.

**Translation of version strings**

Product, feature and component names are often located in the so-called "version strings" as they appear in the software.

Version strings that contain copyright information should always be translated. Copyright information is legal text, so it's written in Standard Written Chinese.

| US English | Cantonese target |
|---|---|
| © 2026 Microsoft Corporation. All rights reserved. | Refer to Microsoft Terminology - Globalization \| Microsoft Learn to check the correct translations of "All rights reserved" and "Microsoft Corporation." |

### 5.3 Copilot predefined prompts

Copilot prompts are the instructions or questions you use to tell Copilot what you want it to do. You can ask Copilot to create or edit content, ask questions, summarize information, and catch up on things.

Across various Microsoft products, you will find an array of predefined prompts designed to guide users in creating, learning, and using Microsoft Copilot.

**Best practices for the localization of Copilot predefined prompts**

Copilot prompts are functional. It is crucial that the translations for Copilot predefined prompts are accurate, consistent, concise, natural, and use the appropriate tone of voice. Please remember that the quality of these translations can significantly influence Copilot responses or outcomes.

- **Be clear and specific:** English prompts are generally questions or requests starting with an action verb. Make sure the target prompts are natural questions or requests. Avoid using vague language. Use clear and specific phrases or keywords.
- **Keep it conversational:** Be consistent with Rune's voice principles. Use simple and natural Cantonese when translating predefined prompts. Avoid adopting a tone that resembles a machine.
- **Be polite and professional:** Use kind and respectful language, as this helps foster collaboration and improves the AI's responsiveness and performance. Don't use slang, jargon or code-mixed English.
- **Use quotation marks:** Use 「」 to show Copilot what to write, modify, or replace for the user.
- **Pay attention to punctuation, grammar, and capitalization:** Clear communication helps collaboration between Copilot and the user.
- **Pay attention to the placement of entity tokens:** An entity token is a placeholder that is used to trigger a pop-up menu in the UI to let customers choose an entity, such as a file, contact or meeting, so that the prompt uses specific data from the specified entity. As with any other placeholder, an entity token is not localizable, and the position of the entity token should make sense in Cantonese word order.

Entity token localization exception: some predefined prompts may be display text (that is, an example), and in such cases the entity token needs to be translated. Read the Dev comment carefully.

Exception example:  
Source string: List key points from [file]  
DevComment=Translate [file]  
Target: 列出 [檔案] 嘅重點

- **Be consistent:** Some English predefined prompts are remarkably similar. Make sure to translate them consistently.

| Source prompt | Target prompt | Comments |
|---|---|---|
| List ideas for a fun remote team building event | 列出一啲適合遙距團隊、又好玩嘅團隊建立活動諗法 | Translation must be clear and specific. |
| What are the goals and topics from the meeting? Format each section with a bolded heading, a bulleted list, and bolded names | 會議嘅目標同主題係乜嘢？每個部分都用粗體標題、項目符號清單同粗體人名嚟排版。 | Use simple and natural language to translate the prompt. |
| ``Propose a new introduction to <entity type='file'>file</entity>`` | ``幫 <entity type='file'>檔案</entity> 寫一段新嘅引言`` | A space is added before and after the tags to conform to the engineering requirements. |
| ``What were the open issues from <entity type='meeting'>meeting</entity>?`` | ``<entity type='meeting'>會議</entity> 有邊啲未解決嘅問題？`` | Use simple and natural language to translate the prompt. |
| Give me ideas for icebreaker activities for a new team | 畀我一啲新團隊破冰活動嘅諗法 | Use conversational language. In a long phrase, 畀我 + thing is clearer than 畀 + thing + 我. |
| ``Create a list of <placeholder>color names inspired by the ocean</placeholder>`` | ``幫我整一張「<placeholder>靈感嚟自海洋嘅顏色名稱</placeholder>」清單`` | Use quotation marks to help Copilot understand the prompt. |

### 5.4 Trademarks

Trademarked names (including Rune and third-party trademarks such as Microsoft) shouldn't be localized unless local laws require translation and an approved translated form of the trademark is available. A list of Microsoft trademarks is available for your reference at the following location: https://www.microsoft.com/en-us/legal/intellectualproperty/Trademarks/

### 5.5 Localization rules for special URLs

- If the URL is embedded in the text and the destination page is already localized, then the translation must be consistent with that on the actual page.
- If the URL is embedded in the text and the destination page is not localized yet, translate the link text and add （英文） at the end of the text so the users know they are going to be directed to an unlocalized website.
  Note: （英文） does not refer to the original English text. These characters must be added as is to let the users know they are going to an English website. Because the text inside is Chinese, use full-width parentheses in documentation. In software strings, use half-width parentheses with a space before them: (英文). See [4.1.15 Punctuation](#4115-punctuation).
- If the URL is not embedded in the text but explicitly mentions the download location or URL destination, the translation must be consistent with that on the actual page if the page is already localized.
- If the URL is not embedded in the text but explicitly mentions the download location or URL destination, translate the link text and add （英文） at the end of the text if the page is not localized yet, so the users know they are going to be directed to an unlocalized website.

Example:
Source: The Windows reference document titled "User Guide," which is available for download at http://www.microsoft.com  
Translation: Windows 參考文件《用戶指南》（英文）可以喺 http://www.microsoft.com 下載。

- If the URL leads to an article that is machine-translated, translate the link text yourself instead of using the machine-translated title, and add （機器翻譯） at the end of the text (in software strings, (機器翻譯)), so the users know they are going to be directed to a machine-translated page.

### 5.6 Reference materials without translations

During translation, you might come across some reference book titles in the appendix. Here are some guidelines for you to follow.

**Localization rules for special reference materials**

- For books that are not translated into Chinese, keep the title in English.
  Source: This article contains comments, corrections, and information in "Introducing Software Localization in Microsoft".  
  Translation: 呢篇文章包含 "Introducing Software Localization in Microsoft" 一書嘅相關註解、更正同資料。
- For chapters and sections that are not translated in the book, keep them in English.
  Source: For information, view the "Industry Today" in "Introducing Software Localization in Microsoft".  
  Translation: 想知多啲，請睇 "Introducing Software Localization in Microsoft" 入面嘅 "Industry Today" 一節。
- If a passage is excerpted from a book that is not translated, keep the original text and add your own translation in parentheses.
  Source: Terminology management is the key to the success of the project. We need to start to collect the terminologies as early as possible in order to keep the content consistent.  
  Translation: Terminology management is the key to the success of the project. We need to start to collect the terminologies as early as possible in order to keep the content consistent.（詞彙管理係項目成功嘅關鍵。我哋要盡早開始收集詞彙，內容先可以保持一致。）

### 5.7 Software considerations

This section refers to all menus, menu items, commands, buttons, check boxes, and so on, which should be consistently translated in the localized product.

#### 5.7.1 Arrow keys

The arrow keys move input focus among the controls within a group. Pressing the right arrow key moves input focus to the next control in tab order, whereas pressing the left arrow moves input focus to the previous control. Home, End, Up, and Down also have their expected behavior within a group. Users can't navigate out of a control group using arrow keys.

#### 5.7.2 Error messages

Error messages are messages sent by the system or a program, informing the user of an error that must be corrected in order for the program to keep running. The messages can prompt the user to take action or inform the user of an error that requires rebooting the computer.

Considering the underlying principles of Rune's voice, translators are encouraged to apply them to ensure the target translation is more natural, empathetic and not robot-like. In Cantonese, the potential complement V唔到 ("can't manage to V") is a short, natural way to say that something failed, and it doesn't blame the user.

In the US product you can often find messages that are phrased differently even though they have the same meaning. Try to avoid this in the localized Cantonese version. Use one standard translation as in the examples below:

| English term | Correct Cantonese translation |
|---|---|
| Press F1 to get Help<br>If you want Help press F1<br>To get Help press F1 | 撳 F1 睇說明 |
| Not enough memory<br>Insufficient memory<br>There is not enough memory | 記憶體唔夠 |
| Save changes to %1?<br>Do you want to save changes to %1? | 要唔要儲存對 %1 嘅變更？ |
| The password isn't correct, so try again. Passwords are case-sensitive. | 密碼唔啱，請再試一次。密碼有分大細楷。 |

**Cantonese style in error messages**

It is important to use consistent terminology and language style in the localized error messages, and not just translate them as they appear in the US product. Keep error messages calm: no exclamation marks, no sentence-final particles that sound impatient (啦, 囉), and no blaming language (你搞錯咗).

**Standard phrases in error messages**

When translating standard phrases, standardize. Note that sometimes the US uses different forms to express the same thing.

The phrases below commonly occur in error messages. When you are translating them, try to use the provided target phrases. However, feel free to use other ways to express the source meaning if they work better in the context.

Examples:

| English | Translation | Example | Comment |
|---|---|---|---|
| Cannot …<br>Could not … | V唔到…<br>冇辦法… | Source: Cannot delete the file.<br>Target: 刪除唔到檔案。 | Use V唔到 for short messages. Use 冇辦法 + V when the verb phrase is long. |
| Failed to …<br>Failure of … | V唔到…<br>…失敗 | Source: Failed to delete the file.<br>Target: 刪除唔到檔案。 | V唔到 is the recommended translation. |
| Cannot find …<br>Could not find …<br>Unable to find …<br>Unable to locate … | 搵唔到… | Source: Unable to locate data source.<br>Target: 搵唔到資料來源。 | n/a |
| Not enough memory<br>Insufficient memory<br>There is not enough memory<br>There is not enough memory available | 記憶體唔夠 | Source: There is not enough memory available to perform the operation.<br>Target: 記憶體唔夠，冇辦法執行呢個操作。 | If another phrase is attached to this type of string, use 冇辦法 + verb. |
| … is not available<br>… is unavailable | 用唔到…<br>暫時用唔到… | Source: Internet access is not available.<br>Target: 而家用唔到互聯網。 | If the subject is a person, this might be 聯絡唔到, 唔喺線 or 唔得閒, depending on the context. |
| You might want to …<br>You may want to … | 建議你…<br>你可以試吓… | Source: You might want to use the latest version.<br>Target: 建議你用最新版本。 | Avoid 你可能想要… |
| Are you sure you want to …? | 確定要…？ | Source: Are you sure you want to delete this file?<br>Target: 確定要刪除呢個檔案？ | |
| Something went wrong. | 出咗問題。 | | |
| Try again later. | 請遲啲再試。 | | |

**Error messages containing placeholders**

When localizing error messages containing placeholders, try to find out what will replace the placeholder. This is necessary for the sentence to be grammatically correct when the placeholder is replaced with a word or phrase. Note that the letters used in placeholders convey a specific meaning, see examples below:

- `%d`, `%ld`, `%u`, and `%lu` mean `<number>`
- `%c` means `<letter>`
- `%s` means `<string>`

Examples of error messages containing placeholders:

- `"Checking Web %1!d! of %2!d!"` means `"Checking Web <number> of <number>."`
- `"INI file "%1!-.200s!" section"` means `"INI file "<string>" section."`

In Cantonese, note that:

1. A classifier (量詞), such as 位, 部, 份, 個, is needed if the placeholder means `<number>`. See [4.1.11 Nouns](#4111-nouns).

| Source | Translation | Notes |
|---|---|---|
| %d users are online. | 而家有 %d 位用戶在線。 | Add the appropriate classifier according to the noun. Introduce the number with 有. |
| %d new emails | %d 封新電郵 | 封 is the classifier for emails. |

2. No space is needed if the placeholder is to be replaced with a localized string.

| Source | Translation | Notes |
|---|---|---|
| Click the Finish button to exit the [Wizard]. | 撳「完成」按鈕離開[Wizard]。 | [Wizard] will be replaced with a localized name. Therefore, there is no need to keep a space between 離開 and [Wizard]. |

3. Check that the sentence still reads naturally when the placeholder is replaced, especially in double-object sentences. See [4.1.20 Syntax](#4120-syntax).

#### 5.7.3 Keyboard shortcuts

Sometimes, there are underlined or highlighted letters in menu options, commands or dialog boxes. These letters refer to keyboard shortcuts, which help the user to perform tasks more quickly. For example, the following menu options: <u>N</u>ew, <u>C</u>ancel, <u>O</u>ptions.

| Keyboard shortcuts special options | Usage: Is it allowed? | Notes |
|---|---|---|
| "Slim characters," such as I, l, t, r, f can be used as keyboard shortcuts | yes | Always convert the lowercase letter to the uppercase one.<br>Example:<br>Source: `E&xit`<br>Target: `結束(&X)` |
| Characters with downstrokes, such as g, j, y, p and q can be used as keyboard shortcuts | yes | Always convert the lowercase letter to the uppercase one.<br>Example:<br>Source: `Re&play`<br>Target: `重播(&P)` |
| Extended characters can be used as keyboard shortcuts | n/a | n/a |
| An additional letter, appearing between brackets after the item name, can be used as a keyboard shortcut | yes | n/a |
| A number, appearing between brackets after the item name, can be used as a keyboard shortcut | yes | n/a |
| A punctuation sign, appearing between brackets after the item name, can be used as a keyboard shortcut | yes | n/a |
| Duplicate keyboard shortcuts are allowed when no other character is available | no | n/a |
| No keyboard shortcut is assigned when no more characters are available (minor options only) | n/a | n/a |

Content writers usually just refer to "keyboard shortcuts" in content for a general audience. In localization, however, we distinguish the following terms:

| Term | Usage |
|---|---|
| access key | A subtype of keyboard shortcut. A letter or number that the user types to access UI controls that have text labels. Access keys are assigned to top-level controls so that the user can use the keyboard to move through the UI quickly.<br>Example: F in Alt+F<br>Example in UI localization: `H&ome`<br>In keyboard shortcuts, most access keys are used with the Alt key. |
| key tip | The letter or number that appears in the ribbon when the Alt key is pressed.<br>In UI localization, the key tip is the last character present in the strings after the grave accent character (\`).<br>Example in UI localization: ``Home`H`` |
| shortcut key | A subtype of keyboard shortcut. A key that the user types to perform a common action without having to go through the UI. Shortcut keys are not available for every command.<br>Example: Ctrl+N, Ctrl+V<br>In keyboard shortcuts, most shortcut keys are used with the Ctrl key. Ctrl+letter combinations and function keys (F1 through F12) are usually the best choices for shortcut keys. |

For Cantonese, the convention of translating strings with keyboard shortcuts is:

"translated text(keyboard shortcut symbol + capitalized Latin key character)"

No space is needed between the translated text and ( ).

Examples:

| Source | Correct example | Incorrect example |
|---|---|---|
| `&Exit` | `結束(&E)` | `結束(E)` |
| `&Print` | `打印(&P)` | `打印(&p)` |
| `Re&play` | `重播(&P)` | `重播 (&P)` |
| `Condition &1` | `條件 1(&1)` | `條件 1(&C)` |
| `&MIME` | `MIME(&M)` | `MIME` |
| `&amp;About` | `關於(&amp;A)` | `關於(&A)` |
| `Show _More Buttons` | `顯示更多按鈕(_M)` | `顯示更多按鈕(&M)` |
| ``Home`H`` | ``常用`H`` | `常用(&H)` |
| ``Co&ndition`O`` | ``條件(&N)`O`` | `條件(&N)O` |
| `&Preview in Multiple Browsers (800 x 600)` | `用多個瀏覽器預覽 (800 x 600)(&P)` | `用多個瀏覽器預覽(&P) (800 x 600)` |

However, there are some other scenarios to be noticed:

1. If a string is followed by an exclamation mark or a question mark, put the keyboard shortcut after it.

| Source | Correct example | Incorrect example |
|---|---|---|
| `&Start!` | `開始！(&S)` | `開始(&S)！` |
| `&Stop?` | `停止？(&S)` | `停止(&S)？` |

2. If a string is followed by a colon, ">" or "...", put the keyboard shortcut before them.

| Source | Correct example | Incorrect example |
|---|---|---|
| `&Search:` | `搜尋(&S)：` | `搜尋：(&S)` |
| `&Next >` | `下一步(&N) >` | `下一步 >(&N)` |
| `A&bout...` | `關於(&B)...` | `關於...(&B)` |
| ``Hyperl&ink...`H`` | ``超連結(&I)...`H`` | ``超連結(&I)`H...`` |

3. If a full sentence ends with a period, put the keyboard shortcut after the period. But if a sentence is long, it is also acceptable to delete the period and add the keyboard shortcut directly, or to put the keyboard shortcut before the first period.

| Source | Target (+) | Comment |
|---|---|---|
| `&I agree that I have read and will be bound by the license agreements for this product.` | `我同意(&I)。我已閱讀本產品的授權合約，並同意受其約束。` | You can put the keyboard shortcut before the first full stop. License acceptance is legal text, so it's written in Standard Written Chinese. |

4. On rare occasions, a source string could only consist of numbers, a single letter or a punctuation mark. In this case, keep it as is.

| Source | Correct example | Incorrect example |
|---|---|---|
| `1` | `1` | `1(&1)` |
| `100%` | `100%` | `100%(&1)` |
| `800 x 600` | `800 x 600` | `800 x 600(&8)` |
| `S` | `S` | `S(&S)` |
| `...` | `...` | `…(&.)` |

#### 5.7.4 Keys

The keyboard is the primary input device used for text input in Microsoft Windows. For accessibility and efficiency, most actions can be performed using the keyboard as well. While working with desktop software such as Rune, you use keys, key combinations and key sequences.

In English, references to key names, like arrow keys, function keys and numeric keys, appear in normal text (not in small caps). Hong Kong keyboards use English key labels, so key names that are printed on the keys stay in English.

**Key names**

| English key name | Cantonese key name |
|---|---|
| Alt | Alt |
| Backspace | Backspace |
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
| Spacebar | 空格鍵 |
| Tab | Tab |
| Up Arrow | 向上鍵 |
| Windows key | Windows 鍵 |
| Print Screen | Print Screen |
| Menu key | 選單鍵 |

Note: In running text, you can add 鍵 after a single key name when it helps readability (撳 Enter 鍵). Don't add 鍵 or 組合鍵 after key combinations.

| English | Cantonese |
|---|---|
| Press Ctrl | 撳 Ctrl |
| Press Ctrl+Alt+Del | 撳 Ctrl+Alt+Del |

#### 5.7.5 Numeric keypad

It is recommended that you avoid distinguishing numeric keypad keys from the other keys, unless it is required by a given application. If it is not obvious which keys need to be pressed, provide necessary explanations.

#### 5.7.6 Shortcut keys

Shortcut keys are keystrokes or combinations of keystrokes used to perform defined functions in a software application. Shortcut keys replace menu commands and are sometimes given next to the command they represent. While access keys can be used only when available on the screen, shortcut keys can be used even when they are not accessible on the screen.

**Standard shortcut keys**

UI command names are labels, so they use standard Hong Kong terms. Follow Microsoft Terminology where it approves a different name.

| US command | US English shortcut key | Cantonese command | Cantonese shortcut key |
|---|---|---|---|
| **General Windows shortcut keys** | | | |
| Help window | F1 | 說明視窗 | F1 |
| Context-sensitive Help | Shift+F1 | 內容相關說明 | Shift+F1 |
| Display pop-up menu | Shift+F10 | 顯示彈出式選單 | Shift+F10 |
| Cancel | Esc | 取消 | Esc |
| Activate\Deactivate menu bar mode | F10 | 啟用/停用選單列模式 | F10 |
| Switch to the next primary application | Alt+Tab | 切換到下一個主要應用程式 | Alt+Tab |
| Display next window | Alt+Esc | 顯示下一個視窗 | Alt+Esc |
| Display pop-up menu for the window | Alt+Spacebar | 顯示視窗彈出式選單 | Alt+空格鍵 |
| Display pop-up menu for the active child window | Alt+- | 顯示使用中子視窗彈出式選單 | Alt+- |
| Display property sheet for current selection | Alt+Enter | 顯示目前選取項目內容 | Alt+Enter |
| Close active application window | Alt+F4 | 關閉使用中應用程式視窗 | Alt+F4 |
| Switch to next window within (modeless-compliant) application | Alt+F6 | 切換到應用程式內下一個視窗 | Alt+F6 |
| Capture active window image to the Clipboard | Alt+Prnt Scrn | 將使用中視窗影像擷取到剪貼簿 | Alt+Prnt Scrn |
| Capture desktop image to the Clipboard | Prnt Scrn | 將桌面影像擷取到剪貼簿 | Prnt Scrn |
| Access Start button in taskbar | Ctrl+Esc | 開啟工作列「開始」按鈕 | Ctrl+Esc |
| Display next child window | Ctrl+F6 | 顯示下一個子視窗 | Ctrl+F6 |
| Display next tabbed pane | Ctrl+Tab | 顯示下一個索引標籤窗格 | Ctrl+Tab |
| Launch Task Manager and system initialization | Ctrl+Shift+Esc | 啟動工作管理員 | Ctrl+Shift+Esc |
| **File menu** | | | |
| File New | Ctrl+N | 檔案 > 新增 | Ctrl+N |
| File Open | Ctrl+O | 檔案 > 開啟 | Ctrl+O |
| File Close | Ctrl+F4 | 檔案 > 關閉 | Ctrl+F4 |
| File Save | Ctrl+S | 檔案 > 儲存 | Ctrl+S |
| File Save as | F12 | 檔案 > 另存新檔 | F12 |
| File Print Preview | Ctrl+F2 | 檔案 > 打印預覽 | Ctrl+F2 |
| File Print | Ctrl+P | 檔案 > 打印 | Ctrl+P |
| File Exit | Alt+F4 | 檔案 > 結束 | Alt+F4 |
| **Edit menu** | | | |
| Edit Undo | Ctrl+Z | 編輯 > 復原 | Ctrl+Z |
| Edit Repeat | Ctrl+Y | 編輯 > 重複 | Ctrl+Y |
| Edit Cut | Ctrl+X | 編輯 > 剪下 | Ctrl+X |
| Edit Copy | Ctrl+C | 編輯 > 複製 | Ctrl+C |
| Edit Paste | Ctrl+V | 編輯 > 貼上 | Ctrl+V |
| Edit Delete | Ctrl+Backspace | 編輯 > 刪除 | Ctrl+Backspace |
| Edit Select All | Ctrl+A | 編輯 > 全選 | Ctrl+A |
| Edit Find | Ctrl+F | 編輯 > 尋找 | Ctrl+F |
| Edit Replace | Ctrl+H | 編輯 > 取代 | Ctrl+H |
| Edit Go To | Ctrl+G | 編輯 > 前往 | Ctrl+G |
| **Help menu** | | | |
| Help | F1 | 說明 | F1 |
| **Font format** | | | |
| Italic | Ctrl+I | 斜體 | Ctrl+I |
| Bold | Ctrl+B | 粗體 | Ctrl+B |
| Underlined\Word underline | Ctrl+U | 底線 | Ctrl+U |
| Large caps | Ctrl+Shift+A | 全部大楷 | Ctrl+Shift+A |
| Small caps | Ctrl+Shift+K | 小型大楷 | Ctrl+Shift+K |
| **Paragraph format** | | | |
| Centered | Ctrl+E | 置中 | Ctrl+E |
| Left aligned | Ctrl+L | 靠左對齊 | Ctrl+L |
| Right aligned | Ctrl+R | 靠右對齊 | Ctrl+R |
| Justified | Ctrl+J | 左右對齊 | Ctrl+J |

#### 5.7.7 Special scenarios

1. In msi installer strings, square brackets enclose variables. Because Cantonese encloses UI names in 「」, UI names in msi strings don't need escaping. If a literal square bracket is needed, escape it as `[\[]` for [ and `[\]]` for ].

| Source text | Cantonese text | Notes |
|---|---|---|
| Please click OK to continue. | 請撳「確定」繼續。 | 「」 isn't interpreted by msi, so no escaping is needed. |

2. Property names don't need to be enclosed in 「」.

| Source text | Cantonese text |
|---|---|
| The ProcessName property contains the name of the process. | ProcessName 屬性包含處理程序嘅名稱。 |

#### 5.7.8 User interface

When localizing UI terms in software strings, enclose UI terms with 「」. As for UI terms in documentation and online help, move the UI out of the `<bold>`, `<italic>` or `<ui>` tags, and enclose it with 「」. Quote UI names exactly as they appear in the localized UI, even if the UI name uses Standard Written Chinese wording.

Example:

| Source text | Cantonese text | Notes |
|---|---|---|
| `In <embeddedLabel>RFID Manager</embeddedLabel>, under the <ui>Processes</ui> node, right-click the RFID process, and then click <ui>Stop</ui>.` | `喺「RFID 管理員」<embeddedLabel></embeddedLabel>嘅「處理程序」<ui></ui>節點下面，用滑鼠右鍵撳 RFID 處理程序，再揀「停止」<ui></ui>。` | See the position of the UI entries and the tags. "Right-click" names the device because the procedure depends on it. 「停止」 is a shortcut menu command, so it takes 揀. |

Note: When program names or the words "Control Panel" appear in English text, enclose them with 「」 only when they are used as a command to run.

The following table lists the types of items that need to be enclosed and need not be enclosed in 「」.

| Type | Need 「」? | English text | Translated text |
|---|---|---|---|
| Check box | Y | Select the Match Case check box. | 剔選「大小寫須相符」核取方塊。 |
| Combo box | Y | In the Font box, type or select the font you want to use. | 喺「字型」方塊度，輸入或者揀你想用嘅字型。 |
| Command button | Y | Click OK. | 撳「確定」。 |
| Menu | Y | The File menu | 「檔案」選單 |
| Window | Y | Untitled - Notepad window | 「未命名 - 記事本」視窗 |
| Folder | Y | My Favorites | 「我的最愛」 |
| Field | Y | the Form field | 「表單」欄位 |
| Button | Y | the Unfold button | 「展開」按鈕 |
| Tab | Y | On the Tools menu, click Options, and then click the View tab. | 喺「工具」選單度，揀「選項」，再揀「檢視」索引標籤。 |
| List box | Y | the Files of type list box | 「檔案類型」清單方塊 |
| Views | Y | Full Screen view | 「全螢幕」檢視 |
| Option button | Y | Select the Portrait option. | 揀「直向」選項。 |
| Dialog box | Y | The Options dialog box | 「選項」對話方塊 |
| Icon | N | Click the Microsoft Edge icon. | 撳 Microsoft Edge 圖示。 |
| View (not capitalized) | N | Switch to normal view. | 轉去標準檢視。 |
| Window (not capitalized) | N | … in the document window | …喺文件視窗入面 |
| Program or group | N | … Microsoft Edge shows the file structure. Click Microsoft Edge to open it. | …Microsoft Edge 會顯示檔案結構。撳 Microsoft Edge 打開佢。 |
| File | N | Open the Letter to Joe file | 打開 Letter to Joe 檔案 |
| Location | N | C:\folder1\file.ext | C:\folder1\file.ext |
| URL | N | Please link to http://www.microsoft.com/hk/ for the detailed information. | 想知詳情，可以去 http://www.microsoft.com/hk/ 睇吓。 |

### 5.8 Voice video considerations

A good product or tutorial video addresses only one intent (one customer problem), is not too long, has high audio quality, has visuals that add to the information, and uses the right language variant/dialect/accent in voiceover. For the Cantonese locale, the voiceover is in Hong Kong Cantonese. On-screen captions should match what is said, in written Cantonese, so that viewers who are deaf or hard of hearing get the same content.

**Successful techniques for voicing video content**

- **Focus on the intent.** Show the best way to achieve the most common task and stick to it.
- **Show empathy.** Understand and acknowledge the viewer's situation.
- **Use SEO (Search Engine Optimization).** Include search phrases in the title, description, and headers so that people can easily find the topic. Many Hong Kong users search in Standard Written Chinese and in English, so consider including those keywords in the description.
- **Talk to the customer as if they're next to you,** watching you explain the content.
- **Record a scratch audio file.** Check for length, pace and clarity.

#### 5.8.1 English pronunciation

Generally speaking, English terms and product names left unlocalized in target material should be pronounced the English way. For instance, Microsoft must be pronounced the English way. However, if Cantonese has an established pronunciation for a common term, the local pronunciation should be used. Loanwords written in Chinese characters (巴士, 的士) are read with their established Cantonese pronunciation.

| Example | Phonetics | Comment |
|---|---|---|
| SecurID | [sɪˈkjʊər aɪ diː] | Read as "Secure ID" in English. |
| .NET | [dɒt net] | "." reads as "dot." |
| Skype | [skaɪp] | Product names are always pronounced the way they are pronounced in the source language. |
| Azure | [ˈæʒər] | Product names are always pronounced the way they are pronounced in the source language. |

**Acronyms and abbreviations**

If an acronym is pronounced like a real word in English, read it as a word (for example, RADIUS is pronounced [ˈreɪdiəs], LAN [læn]). Follow product conventions, for example "sequel" for Microsoft SQL Server. Be careful only to use approved acronyms and abbreviations of terms. Do not use abbreviated forms of fictitious names that appear elsewhere in the documentation in their full form.

Other abbreviations, which cannot be read like real words, should be pronounced letter by letter (for example, HTML is pronounced H-T-M-L). Use standard English letter names, for example H as [eɪtʃ] and Z as the British-style [zɛd], which is the usual form in Hong Kong.

| Example | Phonetics | Comment |
|---|---|---|
| RADIUS | [ˈreɪdiəs] | Read as an English word. |
| LAN | [læn] | Read as an English word. |
| HTML | H-T-M-L | Read letter by letter. |
| URL | U-R-L | Read letter by letter. |
| TCP/IP | T-C-P 斜線 I-P | "/" is read as 斜線 (ce3 sin3, the everyday reading; the dictionary reading ce4 sin3 is also acceptable). |

**URLs**

"http://" should be left out; the rest of the URL should be read entirely.

"www" should be pronounced as "W W W."

In Cantonese voiceover, "." is commonly read as 點 (dim2); the English "dot" is also widely understood. Choose one and use it consistently within a project.

| Example | Phonetics | Comment |
|---|---|---|
| http://www.microsoft.com/hk | W W W 點 Microsoft 點 com 斜線 hk | Read English words the English way. |

**Punctuation marks**

Most punctuation marks are naturally implied by the sound of voice, for example ? ! : ; ,

En dashes (–) used to emphasize an isolated element should be pronounced as a comma, that is, as a short pause.

**Special characters**

Pronounce special characters such as / \ < > + - using the Cantonese names approved in Microsoft Terminology, for example / as 斜線 (ce3 sin3), + as 加 (gaa1), # as 井字 (zeng2 zi6) and * as 星號 (sing1 hou6).

#### 5.8.2 Cantonese pronunciation

Use standard Hong Kong Cantonese pronunciation, as recorded in 《粵語審音配詞字庫》. Avoid the common pronunciation shortcuts known as 懶音 ("lazy sounds"), which can make words ambiguous:

| Feature | Standard | Avoid | Example |
|---|---|---|---|
| n- and l- initials | 你 nei5 | lei5 | 你嘅帳戶 |
| ng- initial | 我 ngo5 | o5 | 我哋 |
| rounded gw- and kw- | 國 gwok3, 廣 gwong2 | gok3, gong2 | 廣告 |
| -ng and -n finals | 港 gong2 | gon2 (sounds like 趕) | 香港 |
| -k and -t finals | 百 baak3 | baat3 (sounds like 八) | 一百 |

Also:

- Use the established reading of each word, including changed tones (變調) in everyday words, for example 相 as soeng2 in 張相 ("a photo").
- Where a character has literary and colloquial readings (文白異讀), use the reading that the word takes in everyday speech, as listed in the dictionary.

#### 5.8.3 Tone

Use a tone matching the target audience, for example a more informal, playful and inspiring tone for Rune and similar consumer apps, or a formal, informative, and factual tone in technical texts.

The tone to be used when localizing into Cantonese should be semi-formal and friendly. Speak with a natural conversational rhythm, not the formal delivery of a news broadcast. When translating software strings and help resources, never talk down to the users; instead, use a friendly tone. Imagine you are helping a friend to get started with the product. The goal is to make users feel comfortable using Rune.

#### 5.8.4 Video voice checklist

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
