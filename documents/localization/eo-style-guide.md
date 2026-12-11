# Rune Localization Style Guide: Esperanto

> This is the **Rune** localization style guide for Esperanto (`eo`, ISO 639-1; `epo`, ISO 639-2/3; Flutter ARB file `lib/l10n/intl_en_EO.arb` with `@@locale: "en_EO"`). It adapts Microsoft's voice and Fluent UI localization principles to Esperanto, grounded in the *Fundamento de Esperanto*, the decisions of the Akademio de Esperanto, *Plena Manlibro de Esperanta Gramatiko* (PMEG v15.5), *Plena Ilustrita Vortaro* (PIV 2026+), Komputeko, Unicode CLDR `eo`, and major open-source Esperanto localization guides (Mozilla, GNOME, LibreOffice, KDE).
>
> Esperanto has no country variant; tags such as `eo-001` or `eo_uy` describe the same language. Because Flutter lacks built-in `MaterialLocalizations` for `eo` (Flutter issue #72422), Rune stores Esperanto under `en_EO` (see [5.5.3 Flutter ARB, ICU MessageFormat, and notices](#553-flutter-arb-icu-messageformat-and-notices)).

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
    - [4.1.5 Capitalization](#415-capitalization)
    - [4.1.6 Compounds](#416-compounds)
    - [4.1.7 Conjunctions](#417-conjunctions)
    - [4.1.8 Loanwords and root adoption](#418-loanwords-and-root-adoption)
    - [4.1.9 Localizing colloquialism, idioms, and metaphors](#419-localizing-colloquialism-idioms-and-metaphors)
    - [4.1.10 Nonbreaking spaces](#4110-nonbreaking-spaces)
    - [4.1.11 Numbers, dates, and times](#4111-numbers-dates-and-times)
    - [4.1.12 Prepositions](#4112-prepositions)
    - [4.1.13 Pronouns](#4113-pronouns)
    - [4.1.14 Punctuation](#4114-punctuation)
    - [4.1.15 Sentence fragments](#4115-sentence-fragments)
    - [4.1.16 Verbs, moods, and transitivity](#4116-verbs-moods-and-transitivity)
- [5 Localization considerations](#5-localization-considerations)
  - [5.1 Accessibility](#51-accessibility)
  - [5.2 Products, features, and version strings](#52-products-features-and-version-strings)
  - [5.3 Frequent errors and conflictive terms](#53-frequent-errors-and-conflictive-terms)
  - [5.4 Trademarks](#54-trademarks)
  - [5.5 Software considerations](#55-software-considerations)
    - [5.5.1 Arrow keys](#551-arrow-keys)
    - [5.5.2 Error messages](#552-error-messages)
    - [5.5.3 Flutter ARB, ICU MessageFormat, and notices](#553-flutter-arb-icu-messageformat-and-notices)
    - [5.5.4 Keyboard shortcuts and access keys](#554-keyboard-shortcuts-and-access-keys)
    - [5.5.5 Keys](#555-keys)
    - [5.5.6 Numeric keypad](#556-numeric-keypad)
    - [5.5.7 Rune desktop and playback shortcuts](#557-rune-desktop-and-playback-shortcuts)
- [6 Rune music and media player domain glossary](#6-rune-music-and-media-player-domain-glossary)

---

# 1 Welcome

Welcome to the **Rune** Localization Style Guide for Esperanto. This guide will help you localize Rune's UI, documentation, and related content in a way that reflects Rune's voice—adapted from Microsoft's Fluent voice principles.

Before you dive in:

- Make sure you understand the key tenets of Rune's voice.
- Familiarize yourself with the recommended style references in Esperanto and Rune's canonical domain glossary ([Section 6](#6-rune-music-and-media-player-domain-glossary)).

Esperanto differs from national languages in three ways that affect almost every topic below:

- **There is no national standard body or country market.** The norm is the *Fundamento de Esperanto* (1905), which the Declaration of Boulogne makes untouchable, plus the decisions of the Akademio de Esperanto. Beyond that, usage is described by reference grammars and dictionaries (PMEG, PIV) rather than prescribed by law.
- **The audience is international.** Readers have many different first languages. Avoid expressions that only make sense through English, French, or any other national language, and prefer words built from established Esperanto roots, which every reader can analyze.
- **The alphabet has six letters with diacritics** (`ĉ`, `ĝ`, `ĥ`, `ĵ`, `ŝ`, `ŭ`). Always use the real precomposed Unicode letters in localized content. Surrogate spellings (`cx`, `ch`, `c^`) are only for technical contexts where Unicode is impossible; see [4.1 Grammar, syntax and orthographic standards](#41-grammar-syntax-and-orthographic-standards) (*The alphabet and substitute spellings*).

## 1.1 Reference material

Unless this style guide or Rune's domain glossary ([Section 6](#6-rune-music-and-media-player-domain-glossary)) provides alternative instructions, use the orthography, grammar, and terminology in the following publications. Record any newly approved Rune terms in [Section 6](#6-rune-music-and-media-player-domain-glossary) so later translators stay consistent.

**Normative references**

Adhere to these normative references. When more than one solution is possible, consult the other topics in this style guide for guidance.

1. *Fundamento de Esperanto*, Zamenhof, L. L., Paris, Hachette, 1905 (*Antaŭparolo*, *Gramatiko*, *Ekzercaro*, *Universala Vortaro*), together with the *Oficialaj Aldonoj al la Universala Vortaro* published by the Akademio de Esperanto.
2. *Akademia Vortaro*, Akademio de Esperanto, online edition (https://www.akademio-de-esperanto.org). Lists the official roots. The Akademio's decisions and recommendations are published separately on the same site as *Oficialaj Informoj*; no. 6 (21 January 2007) concerns substitute spellings of the supersigned letters.
3. *La Plena Ilustrita Vortaro de Esperanto* (PIV). Online edition PIV 2026+: https://vortaro.net (the official PIV since November 2026). The 2020 edition (Sennacieca Asocio Tutmonda, Paris) remains available at https://2020.vortaro.net.
4. *Plena Manlibro de Esperanta Gramatiko* (PMEG), Wennergren, B., current online edition (v15.5): https://bertilow.com/pmeg/.

**Informative references**

These sources provide supplementary terminology and open-source UI precedents:

1. *Reta Vortaro* (ReVo), online dictionary: https://reta-vortaro.de.
2. *Komputeko – Prikomputila terminokolekto*, Nevelsteen, Y. (E@I / UEA), online: https://komputeko.net.
3. *Style Guide Esperanto (eo)*, Mozilla localization community: https://mozilla-l10n.github.io/styleguides/eo/, alongside Transvision (https://transvision.mozfr.org) for terms established in Firefox.
4. GNOME, LibreOffice, and KDE Esperanto localization teams (for desktop UI conventions).
5. *Plena Analiza Gramatiko de Esperanto* (PAG), Kalocsay, K. and Waringhien, G., 5th ed., Rotterdam, UEA, 1985.
6. Unicode CLDR locale data for `eo` (dates, numbers, plural rules, quotation marks, list patterns): https://cldr.unicode.org.
7. Lingva Konsultejo of the Akademio de Esperanto (advisory service for usage questions).

---

# 2 Rune voice (adapted from Microsoft voice)

Rune's product personality comes through in our voice and tone—what we say and how we say it. Inspired by Microsoft's Fluent design and voice principles, Rune's user experience hinges on crisp simplicity.

Three principles form the foundation of our voice:

- **Warm and relaxed:** We're natural. Less formal, more grounded in honest conversations. Occasionally, we're fun.
- **Crisp and clear:** We're to the point. We write for scanning first, reading second. We make it simple above all.
- **Ready to lend a hand:** We show users we're on their side. We anticipate their real needs and offer helpful information at just the right time.

Rune's voice targets a broad set of listeners, from audiophiles and power users to casual listeners. Use technical audio and library terms where precision is needed, and common, everyday words everywhere else.

## 2.1 Choices that reflect Rune voice

Translating into Esperanto in a way that reflects Rune's voice means choosing words and grammatical structures that reflect the same style and intent as the source text.

The general style should be clear, friendly, and concise. Use language that resembles the Esperanto spoken at meetings, in clubs, and in online communities, rather than heavy nominalized prose. Esperanto readers value transparent word building: a word built from familiar roots (*elŝuti*, *retumilo*, *pasvorto*, *dosierujo*) is friendlier than an opaque international loan (*daŭnlodi*, *brovsero*, *foldero*).

Because Rune's voice is conversational, literal translation often sounds stiff or confusing. Focus on the intent of the message and what the listener needs to know to complete the task.

**IMPORTANT:** The sample translations in Sections 2–5 illustrate style and grammar; for locked Rune UI terminology, always follow [Section 6 Rune music and media player domain glossary](#6-rune-music-and-media-player-domain-glossary).

### 2.1.1 Flexibility

Adapt translated strings so that they read naturally in Esperanto. Understand the whole intent of the sentence or dialog, then write it directly in idiomatic Esperanto. Esperanto's flexible word order and productive word building often allow a shorter, cleaner sentence than English.

| English example | Esperanto example |
|---|---|
| **Your music library, everywhere**<br>Managing folders, tags, and playlists across devices can be tedious, but Rune makes it easy to browse and listen from anywhere. | **Via muzikbiblioteko, ĉie**<br>Kun Rune vi facile foliumas kaj aŭskultas viajn trakojn en iu ajn aparato. |
| **Keep your collection in sync**<br>Connect your desktop library and stream to your phone or tablet over your local network. Even if you switch devices mid-album, your playback queue stays right where you left off. | **Tenu vian kolekton sinkronigita**<br>Konektu vian labortablan bibliotekon kaj fluigu ĝin al via telefono aŭ tabulkomputilo per via loka reto. Eĉ se vi ŝanĝas aparaton meze de albumo, via atendovico restas ĝuste tie, kie vi haltis. |

### 2.1.2 Word choice

**Terminology**

Use terminology from [Section 6](#6-rune-music-and-media-player-domain-glossary) and established reference resources. Prefer roots that appear in the *Fundamento* or among the official roots of the Akademio. Use newer roots (*neologismoj*) only when no established word or transparent derivation exists, and verify them in PIV and Komputeko first.

**Never call Rune an "app"**

Across all locales, **never** refer to Rune as an app (*aplikaĵo* or *apo*). Always refer to **Rune** by name, or use **reproduktilo** (for "player") / **Rune-reproduktilo** (for "Rune Player"). Reserve *aplikaĵo* strictly for third-party or external applications when an English string refers to other software on the user's device.

**Short word forms and everyday words**

Rune's en-US voice prefers short, everyday words. Esperanto builds concise native words by combining roots and affixes (*re-*, *mal-*, *-ilo*, *-ejo*, *-ujo*). However, avoid unestablished English clippings such as *demo*, *apo*, or *info*:

| en-US source term | Esperanto word | Esperanto word usage |
|---|---|---|
| demo | prova versio, demonstraĵo | Use *prova versio* for a trial version and *demonstraĵo* for a demonstration. Don't use *demo* as a noun. |
| gigabyte / GB | GB | After a number, use the symbol with a nonbreaking space: `vi bezonos 2 GB por…`. Spell out *gigabajto* only in running text without a number. |
| email account | retpoŝta konto | Short and transparent. Use *retpoŝto* for the service, *retmesaĝo* for one message, *retadreso* or *retpoŝta adreso* for the address. |
| PC | komputilo | Esperanto has no established abbreviation for "personal computer". Use *komputilo*; use *persona komputilo* only when contrasting with other devices. |
| app (third-party only) | aplikaĵo | Use *aplikaĵo* (never *apo*) only for external/third-party apps. For Rune itself, always use **Rune** or **reproduktilo**. |
| info | informo, informoj | Full form. "More info" → *Pli da informo*. |

**Synonyms**

In running text, prefer the everyday synonym in the right column to the heavier term in the left column, except when quoting an already localized UI element:

| Formal / heavy eo term | Preferred everyday synonym |
|---|---|
| deziri | voli |
| utiligi | uzi |
| efektivigi, plenumi | fari |
| aktivigi / malaktivigi (not as UI term) | ŝalti / malŝalti |
| instali denove | reinstali |
| komenci (not as UI term) | ekigi |
| forviŝi | forigi |

In UI controls, keep one consistent term across the product (for example, *Forigi* for Delete and *Nuligi* for Cancel—never mix *Nuligi* and *Rezigni* for the same button role).

### 2.1.3 Word-to-word translation

Avoid literal word-for-word translations, which sound stiff and unnatural. In Esperanto, literal translation shows up most often in three places: English word order copied verbatim, English noun stacks rendered as chains of *de* phrases (or uncompounded noun piles), and English *-ing* forms rendered with participles where a noun in *-ado* or a simple verb is more natural.

| English text | Correct Esperanto translation | Incorrect Esperanto translation |
|---|---|---|
| Rediscover your music library | Remalkovru vian muzikbibliotekon | Nova maniero uzi vian muzikbibliotekon |
| **Feel free to explore**<br>Browse your albums, view smart mixes, and discover tracks based on what you already listen to. | **Esploru libere**<br>Foliumu viajn albumojn, rigardu inteligentajn miksaĵojn kaj malkovru trakojn laŭ tio, kion vi jam aŭskultas. | **Sentu vin libera esplori**<br>Foliumu viajn albumojn, vidu inteligentajn miksaĵojn kaj akiru trakojn bazitajn sur tio, kion vi jam aŭskultas. |
| Playing on your devices | Ludata en viaj aparatoj | Ludanta sur viaj aparatoj |
| Trusted | Fidinda | Fidita |
| **Simple sharing with anyone**<br>Share playlists and track links with your friends—no worrying about file formats or what software they use. | **Kunhavigu facile kun iu ajn**<br>Kunhavigu ludlistojn kaj trakligilojn kun viaj amikoj: ne plu zorgoj pri dosierformoj aŭ pri ilia programaro. | **Simpla dividado kun iu ajn**<br>Dividu ludlistojn kaj trakligilojn kun viaj amikoj—neniu zorgado pri dosierformaj limoj aŭ kian programaron ili havas. |

### 2.1.4 Words and phrases to avoid

Avoid heavy bureaucratic constructions in favor of direct, everyday Esperanto syntax:

| en-US source | Esperanto word to avoid | Esperanto word/phrase |
|---|---|---|
| (when) appropriate | (kiam) konvenas, (se) taŭgas | (kiam) eblas / (se) necesas |
| …and then… | kaj sekve de tio… | kaj poste… / kaj tiam… |
| about | koncerne, rilate al | pri |
| as long as… | kondiĉe, ke… | se… |
| ask for | postuli (for "ask for"; *postuli* means "require", see [4.1.16](#4116-verbs-moods-and-transitivity)), peti la disponigon de | peti |
| because | pro la fakto, ke | ĉar |
| detect | detekti (an error) | trovi (eraron) |
| follow these steps… | efektivigu la sekvajn paŝojn… | faru jene… / sekvu tiujn ĉi paŝojn… |
| however | malgraŭ tio, spite al tio | sed / tamen |
| if | en la okazo, ke | se |
| in addition,… | krom tio menciindas, ke… | ankaŭ… / krome… |
| in conjunction with | kune kun, kombine kun | kun |
| in order to | kun la celo de, cele al | por |
| please | bonvolu (in routine UI instructions) | (omit; use the *-u* form directly) |
| provide | provizi, liveri | doni |
| reinstall | instali denove | reinstali |
| request | postuli | peti |
| subsequent | subsekva | sekva / posta |
| to have the opportunity to | havi la eblecon | povi |
| try again | bonvolu reprovi | reprovu / provu denove |

## 2.2 Sample voice text

The source and target phrase samples below illustrate Rune's voice in Esperanto.

### 2.2.1 Address the user to take action

| en-US source | Esperanto | Explanation |
|---|---|---|
| The password isn't correct, so try again. Passwords are case-sensitive. | La pasvorto ne ĝustas. Reprovu. Pasvortoj distingas majusklojn kaj minusklojn. | Short, friendly guidance without filler *bonvolu*. |
| This server address didn't work. Check it and try again. | Tiu ĉi serviladreso ne funkciis. Kontrolu ĝin kaj reprovu. | Direct, polite volitive without *bonvolu*. |
| All ready to go | Ĉio pretas | Casual, concise completion message. |
| Would you like to continue? | Ĉu vi volas daŭrigi?<br>Ĉu daŭrigi? | Conversational *voli* (not *deziri*), or concise infinitive *Ĉu daŭrigi?* in compact dialogs. |
| Give your library a name—any name you want. If you want to change the appearance, switch the theme in Settings. | Donu al via biblioteko nomon, kian ajn vi volas. Se vi volas ŝanĝi la aspekton, ŝanĝu la temon en Agordoj. | Direct second-person *vi*, using Rune's locked term *temo* for theme (not *etoso*, which is reserved for *mood*). |

### 2.2.2 Explanatory text and providing support

| en-US source | Esperanto | Explanation |
|---|---|---|
| The changes are saved, but Rune needs to restart for them to take effect. After it restarts, we'll resume where you left off. | La ŝanĝoj estas konservitaj, sed Rune devas restarti, por ke ili efiku. Post la restarto ni daŭrigos de tie, kie vi haltis. | Natural, reassuring tone. Note the volitive *efiku* after *por ke* (see [4.1.16](#4116-verbs-moods-and-transitivity)). |
| If you restart now, any unsaved playlist changes could be lost. | Se vi restartigos Rune nun, nekonservitaj ŝanĝoj en ludlistoj povos perdiĝi. | Esperanto uses future (*restartigos*, *povos*) with an explicit object (*Rune*) because the restart has not happened yet. |
| This track will be automatically added to the queue after the current scan finishes. | Tiu ĉi trako aŭtomate aldoniĝos al la atendovico, kiam la nuna skanado finiĝos. | Intransitive *aldoniĝos* avoids a heavy passive. |
| Something went wrong! Unable to locate the selected library folder. | Ho ve! Ne troviĝis la elektita biblioteka dosierujo. | Short, empathetic, and clear without jargon. |

### 2.2.3 Promoting a feature

| en-US source | Esperanto | Explanation |
|---|---|---|
| Cover Wall turns your album artwork into a living mosaic. Pick any album to start listening right away. | Kovrilmuro transformas viajn albumkovrilojn en vivan mozaikon. Elektu ajnan albumon por tuj ekigi la ludadon. | Keeps the listener as the protagonist; uses locked Rune terms (*kovrilmuro*, *albumkovrilo*). |
| Roaming mode automatically queues tracks that match the mood of what you're listening to. | Vagada reĝimo aŭtomate aldonas al la atendovico trakojn, kiuj kongruas kun la etoso de tio, kion vi aŭskultas. | Clear, active, and consistent with Rune's glossary (*vagado*, *reĝimo*, *atendovico*, *trako*). |

### 2.2.4 Providing how-to guidelines

| en-US source | Esperanto | Explanation |
|---|---|---|
| To go back and keep your changes, select Cancel and finish what you need to. | Por reiri kaj konservi viajn ŝanĝojn, elektu Nuligi kaj finu tion, kion vi bezonas fari. | Input-neutral *elektu* and direct second person. |
| To pair a device, scan the QR code or enter the server address shown on your desktop. | Por parigi aparaton, skanu la QR-kodon aŭ tajpu la serviladreson montratan en via labortabla komputilo. | Concise, step-focused instructions. |
| Enter your server credentials. When you connect to the local network, Rune will sync your library automatically. | Tajpu viajn servilajn akreditaĵojn. Kiam vi konektiĝos al la loka reto, Rune aŭtomate sinkronigos vian bibliotekon. | Uses locked terms (*akreditaĵoj*, *biblioteko*) and future tense in the *kiam* clause. |

---

# 3 Inclusive language

Rune reaches listeners around the globe, so all our communications should be inclusive, accessible, and culturally neutral.

**General guidelines**

- **Comply with local language laws.** Esperanto has no official national status, but content shipped in a given market must still meet that market's legal requirements (for example consumer-protection notices).
- **Use plain language.** Prefer straightforward, concrete, familiar roots and regular derivations over rare neologisms, and several clear words over one overloaded compound.
- **Be mindful of geography and culture.** Avoid examples tied to a single country's holidays, currency, or customs unless the content is region-specific. For country names, follow PIV and the Akademio's recommendations; where both *-io* and *-ujo* forms exist (*Francio / Francujo*), use one form consistently throughout the product.
- **Avoid stereotypes, profanity, and biased or militaristic jargon.** Avoid derogatory derivations with *-aĉ-* applied to people, and replace biased or violent technical metaphors:

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| primary/subordinate | master/slave | ĉefa/subordigita | mastro/sklavo |
| allow list / block list | whitelist / blacklist | permeslisto / bloklisto | blanka listo / nigra listo |
| perimeter network | demilitarized zone (DMZ) | perimetra reto | senmilitigita zono |
| stop responding | hang | ĉesi respondi, ne respondas | pendi, frostiĝi |
| expert | guru | fakulo, spertulo | guruo |
| colleagues; everyone; all | guys; ladies and gentlemen | kolegoj; ĉiuj; karaj ĉeestantoj | knaboj; sinjorinoj kaj sinjoroj |
| parent | mother or father | gepatroj; patro aŭ patrino | patroj (meant for both); patrino (as default carer) |

## 3.1 Avoid gender bias

Esperanto has **no grammatical gender**: nouns have no gender class, and articles and adjectives never change for gender. Most noun roots are inherently gender-neutral (*uzanto*, *programisto*, *aŭtoro*, *artisto*, *muzikisto*, *persono*, *homo*, *infano*). The suffix *-ino* marks a female, and the prefix *ge-* means "of both sexes together" (*gepatroj*, *gefratoj*). A small group of traditional roots is male by default (*patro*, *frato*, *filo*, *viro*, *knabo*, *sinjoro*, *edzo*, *reĝo*, *onklo*, *nevo*).

Gender bias in Esperanto therefore comes from three habits: using male-default roots for everyone, adding *-ino* when sex is irrelevant, and using *li* for a person of unknown gender.

| Use this | Not this |
|---|---|
| personaro, laborantoj | viroj (meant for all staff) |
| artistoj (neutral) | artistoj kaj artistinoj (where sex is irrelevant) |
| gepatroj | patroj (meant for parents) |
| gefratoj | fratoj (meant for siblings) |
| homaro | viraro (meant for humankind) |
| Estimata kliento / Saluton | Estimata sinjoro |

Don't use gendered pronouns (*li*, *ŝi*) in generic references. Instead:

- Address the reader directly with *vi*.
- Use the gender-neutral plural *ili*.
- Repeat the neutral noun (*la persono*, *la uzanto*, *la artisto*).
- Use *tiu*, *kiu*, or *oni*: *Kiu kreis la ludliston, tiu povas ŝanĝi ĝin.*
- Don't use *ĝi* for a person (readers today perceive it as dehumanizing).
- Don't use slashed forms (*li/ŝi*, *ŝli*) in product text.

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| Listeners can customize their libraries across devices. | A listener can customize his library across his devices. | Aŭskultantoj povas personecigi siajn bibliotekojn en diversaj aparatoj. | Aŭskultanto povas personecigi sian bibliotekon, kaj li povas uzi ĝin en siaj aparatoj. |
| When the creator shares a playlist… | When the creator shares her playlist… | Kiam la kreinto kunhavigas ludliston… | Kiam la kreintino kunhavigas sian ludliston… |

**The pronoun *ri***

*Ri* is the most widespread proposal for a gender-neutral third-person singular pronoun, though it is not official. In response #50 (*Kiam konvenas nek "li" nek "ŝi"*, 24 June 2020), the Akademio's Lingva Konsultejo—stressing that it is purely advisory (*"instanco nure konsila, sed neniel decida"*)—noted that no single expression had yet been accepted by the whole language community (*"ĝis nun ne aperis esprimo akceptita de la tuta lingvokomunumo"*). PMEG has described *ri* without discouraging it since 2019. In Rune:

- Don't use *ri* for generic references in UI or documentation; rewrite using the strategies above.
- Do use *ri* when writing about a real person who uses it.
- Don't use informal/non-standard forms such as *-iĉ-* or singular *gepatro* in product text.

## 3.2 Accessibility

Rune is built so everyone, including people with disabilities, can enjoy and manage their music effortlessly.

**Focus on people, not disabilities.** Avoid words implying pity (*suferas de*, *viktimo de*), and mention a disability only when relevant.

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| person with a disability | handicapped | persono kun handikapo | handikapulo, kriplulo |
| person without a disability | normal person; healthy person | persono sen handikapo | normala homo; sana homo |

**Use input-neutral verbs.** Avoid verbs tied to a single input device in general instructions:

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| Select | Click | Elekti | Alklaki; Frapeti |

Use *alklaki* only when an action genuinely requires a mouse (for example, *alklaku dekstre* or *mezklaki*), and *frapeti* only in touch-only instructions.

**Keep sentences short and screen-reader friendly.** Aim for one main verb per sentence, spell out words like *kaj*, *pli*, *minus*, and *proksimume* in prose (avoid `&`, `+`, `-`, `<>`, `~`, `→`), and **always use the real Unicode letters `ĉ`, `ĝ`, `ĥ`, `ĵ`, `ŝ`, `ŭ`**—screen readers and speech synthesizers misread surrogate spellings (`cx`, `ch`) letter by letter.

---

# 4 Language-specific standards

This part of the style guide contains grammar, syntax, orthography, and formatting rules specific to Esperanto.

## 4.1 Grammar, syntax and orthographic standards

**The alphabet and substitute spellings**

The Esperanto alphabet has 28 letters: `a b c ĉ d e f g ĝ h ĥ i j ĵ k l m n o p r s ŝ t u ŭ v z`. The letters `q`, `w`, `x`, and `y` appear only in unadapted foreign names, trademarks, and technical symbols (*Wi-Fi*, *QR-kodo*, *x-akso*, *YouTube*).

- Always use precomposed Unicode characters: U+0108 (`Ĉ`), U+0109 (`ĉ`), U+011C (`Ĝ`), U+011D (`ĝ`), U+0124 (`Ĥ`), U+0125 (`ĥ`), U+0134 (`Ĵ`), U+0135 (`ĵ`), U+015C (`Ŝ`), U+015D (`ŝ`), U+016C (`Ŭ`), and U+016D (`ŭ`). Never use combining accents or look-alike characters from other scripts, and never drop the breve on `ŭ` (*Paŭzi*, never *Pauzi*).
- The *Fundamento* allows the h-system (*ch, gh, hh, jh, sh*, and *u* for *ŭ*) only when printing technology lacks the letters. In *Oficialaj Informoj* no. 6 (21 January 2007, *Pri apartaj teknikaj bezonoj rilate al niaj alfabeto kaj ortografio*), the Akademio de Esperanto clarified that substitute combinations (*"aliaj signoj aŭ signokombinoj"*, which covers the x-system: *cx, gx, hx, jx, sx, ux*) are tolerated strictly as a technical expedient when Unicode is impossible—never as an alternative spelling in normal text.
- In localized UI, documentation, and help, real Unicode letters are always available, so substitute systems are forbidden. Use ASCII only where technical constraints demand it (for example, code identifiers or ASCII-only URL slugs), preferring the x-system or a synonym without supersigned letters.

| Context | Correct | Incorrect |
|---|---|---|
| UI text | Ŝanĝi la pasvorton | Sxangxi la pasvorton / Shanghi la pasvorton |
| URL slug (ASCII only) | `/eo/sxangxi-pasvorton` or `/eo/pasvorto` | `/eo/shanghi-pasvorton` |
| File name (ASCII only) | `agordoj-cxefaj.txt` | `agordoj-chefaj.txt` |

### 4.1.1 Abbreviations

Abbreviate in the UI only when space is genuinely constrained. Esperanto forms abbreviations in two ways (PMEG):

- **By truncation, with a period:** initial letters ending in a consonant where possible (*ekz.* for *ekzemple*, *proks.* for *proksimume*). Omit at least two letters.
- **By omission, with a hyphen:** first and last letters joined by a hyphen, keeping the grammatical ending (*s-ro* for *sinjoro*, *d-ro* for *doktoro*, *n-ro* for *numero*), which inflects normally (*s-roj*, *n-ron*).

Guidelines:

- Multi-word abbreviations may be written with or without periods (*ktp* or *k.t.p.*); pick one style per product (without periods is preferred in UI).
- Avoid ambiguous abbreviations (*min.* can mean *minuto* or *minimume*; spell one out).
- Avoid abbreviations in full sentences that a screen reader will read aloud when the full word fits.

| Expression | Acceptable abbreviation |
|---|---|
| ekzemple | ekz. |
| kaj tiel plu | ktp / k.t.p. |
| kaj aliaj, kaj aliaj aferoj | k.a. |
| tio estas | t.e. |
| tiel nomata | t.n. |
| bonvolu | bv. |
| vidu | vd. |
| komparu | kp. |
| ĉirkaŭ, proksimume | ĉ., proks. |
| ĉapitro | ĉap. |
| paĝo / paĝoj | p. / pp. |
| numero | n-ro |
| sinjoro / sinjorino | s-ro / s-ino |
| doktoro | d-ro |
| maksimume / minimume | maks. / min. |

Unit and currency symbols (*m*, *l*, *km*, *h*, *kB*, *MB*, *kHz*, *€*) are international symbols, not abbreviations, and never take a trailing period.

### 4.1.2 Acronyms

An acronym has no Esperanto grammatical ending, so it cannot directly take plural *-j* or accusative *-n*. Inflect it through a preceding word or join it to an Esperanto noun with a hyphen:

- *la USB-pordoj* (not *la USBj*), *tri FLAC-dosierojn*, *QR-kodo*.
- Derivations take a hyphen: *UEA-ano*, *HTML-a*, *FLAC-a* (prefer *konverti al FLAC* over *FLAC-igi* in UI).
- Number agreement appears on the noun or determiner: *du USB-memoriloj*.

**Localized vs. unlocalized acronyms**

Don't invent Esperanto acronyms for English technical acronyms. Keep widely understood international acronyms as-is without spelling them out: `ANSI`, `ISO`, `IP`, `USB`, `URL`, `HDMI`, `PDF`, `VPN`, `FLAC`, `MP3`, `ALAC`, `AAC`, `DNS`, `HTTP`, `S3`, `QR`.

If an acronym is unfamiliar to general listeners, spell out the Esperanto name on first mention followed by the English acronym in parentheses (and optionally the full English term in italics if needed):

| en-US source | Esperanto |
|---|---|
| Uninterruptible power supply (UPS) management. | Administrado de la nerompebla elektroprovizo (UPS). |
| This setting controls whether Rune streams over Digital Living Network Alliance (DLNA) devices. | Tiu ĉi agordo determinas, ĉu Rune elsendas al aparatoj per la normo DLNA (*Digital Living Network Alliance*). |

### 4.1.3 Adjectives

Adjectives end in *-a* and agree with the noun they modify in number (*-j*) and case (*-n*): *nova trako*, *novaj trakoj*, *Elektu la novajn trakojn*. Predicative adjectives also agree in number: *La dosieroj estas malfermitaj*, *Dinamikaj koloroj*.

With *neniu* ("no/none"), keep number agreement consistent: either singular (*Neniu datumo trovita*) or plural (*Neniuj datumoj disponeblaj*)—never mixed (*Neniu datumoj*).

Adjectives of nationality and language are lowercase in Esperanto (*japana*, *ĉina*, *angla*):

| en-US source | Esperanto |
|---|---|
| Column "{column}" combines sorting for Japanese and Chinese characters. | La kolumno “{column}” kombinas ordigon por japanaj kaj ĉinaj signoj. |

**Adjective, compound, or *de* phrase**

Use an adjective for a kind or property, a compound when compact and natural, and *de* for a specific relation (*kata nomo* = a cat-like name vs. *nomo de kato* = the name of a cat):

| en-US source | Esperanto (preferred) | Esperanto (avoid) |
|---|---|---|
| File size | Grando de dosiero / Dosiergrando | Dosiera grando |
| Security settings | Sekurecaj agordoj | Agordoj de sekureco |

**Possessive adjectives**

Repeating *via* in every sentence sounds heavy in Esperanto. Replace *via* with *la* (or omit it) when ownership is obvious; keep *via* when clarity or warmth calls for it. Keep *mia* when it is part of a personal UI label (*Mia biblioteko*, *Miaj ludlistoj*).

| en-US source | Esperanto |
|---|---|
| Name your settings file | Nomu la agordodosieron |
| Enter your server address | Tajpu vian serviladreson |
| Pick a folder on your computer | Elektu dosierujon en la komputilo |
| Your audio hardware cannot play files like the current file. | Tiaj dosieroj ne estas ludeblaj per la nuna sonaparataro. |

**Reflexive *sia***

When the owner is the third-person subject of the same clause, always use reflexive *sia* (*sian*, *siaj*), never *lia*, *ŝia*, *ĝia*, or *ilia*:

| en-US source | Esperanto (correct) | Esperanto (incorrect) |
|---|---|---|
| Rune saves its settings automatically. | Rune aŭtomate konservas siajn agordojn. | Rune aŭtomate konservas ĝiajn agordojn. |
| Users can change their passwords. | Uzantoj povas ŝanĝi siajn pasvortojn. | Uzantoj povas ŝanĝi iliajn pasvortojn. |

### 4.1.4 Articles

Esperanto has only one article, the invariable definite article *la*. There is no indefinite article ("a track" = *trako*).

- Don't translate "a/an" as *unu* unless the quantity one matters.
- Use *la* for something specific or already known in context: *Elektu la butonon Konservi.*
- Omit *la* in UI commands, labels, and titles where English omits articles: *Malfermi dosieron*, *Nova dosierujo*.
- Never use the poetic elision *l'* in product text.

| en-US source | Esperanto | Usage note |
|---|---|---|
| query clause | kondiĉo de serĉomendo | Use *la kondiĉo de la serĉomendo* when referring to a specific query; omit articles in general labels. |

**Unlocalized and localized feature names**

Unlocalized product and protocol names take no article (*Aldonaĵo por Subsonic*, *Konekto per AirPlay*). Localized feature names take no article when treated as a proper name (*Kovrilmuro*), and take *la* when headed by a common noun (*la vagada reĝimo*, *la biblioteka listo*).

### 4.1.5 Capitalization

Follow **strict sentence-style capitalization** across all UI elements (commands, buttons, menu items, dialog titles, settings headers, tab labels, headings, and captions): capitalize only the first word and proper nouns. Never copy English Title Case.

| en-US source | Esperanto |
|---|---|
| From the File menu, turn off Auto-Scan. | En la menuo Dosiero, malŝaltu Aŭtomatan skanadon. |
| Open File | Malfermi dosieron (not *Malfermi Dosieron*) |
| Quick Reference Guide | Rapida gvidilo |
| Working with Playlists | Labori kun ludlistoj |

Modifier key names are capitalized as proper key labels (*Stir*, *Maj*, *Alt*); keep the letter case in combinations as in the source (*Stir+F*, *Stir+Maj+A*).

| Item | Initial capital in English? | Initial capital in Esperanto? | Example |
|---|---|---|---|
| Adjectives of nationality | Yes | No | argentina, brazila, nederlanda, rusa |
| Nouns of nationality and people | Yes | No | argentinano, brazilano, nederlandano, ruso |
| Names of days, months, seasons | Yes | No | lundo, januaro, printempo |
| Names of languages (adjectival) | Yes | No | la angla, la franca, la germana |
| Language names as O-nouns (*Esperanto*, *Latino*) | Yes | Yes (noun only) | Esperanto; but *esperanta*, *esperantisto*, *esperantlingva* |
| Names of countries, cities, organizations | Yes | Yes | Francio, Tokio, Universala Esperanto-Asocio |
| Titles before names | Yes | No | s-ro Zamenhof, d-ro Ludoviko Zamenhof |

> Note: Month names are lowercase in PIV and in this guide. Usage is divided: PMEG (§35.5) recommends capitalizing month names (while keeping weekdays lowercase), and Unicode CLDR `eo` uses lowercase in modern builds (historically capitalized in older builds). Keep month casing consistent throughout Rune.

**Capitals with diacritics**

Capital letters must always keep their diacritics (`Ĉ`, `Ĝ`, `Ĥ`, `Ĵ`, `Ŝ`, `Ŭ`), including in all-caps text: *ŜANĜI*, never *SHANGHI* or *SANGI*.

### 4.1.6 Compounds

Esperanto builds compounds freely by joining roots and affixes. Keep them transparent and scannable:

- **Head-final:** The main element comes last (*dosierujo*, *ludlisto*, *kovrilbildo*, *atendovico*).
- **Write as one word** without a hyphen where readable (*dosiernomo*, *uzantnomo* or *uzantonomo*). Never leave uncompounded English noun stacks (*Meza Klako Ago*, *Reprodukto Reĝimo*, *Sistemo Lingvo* → *Ago de mezklako*, *Reproduktreĝimo*, *Sistema lingvo*).
- **Use a hyphen** with foreign proper names, acronyms, numbers, or `ĉi`-adverbs (*Rune-aparato*, `Apple-konto`, `USB-pordo`, `FLAC-dosiero`, `64-bita`, `ĉi-sube`, `beta-versio`)—keep the following Esperanto noun lowercase (`API-ŝlosilo`, not `API-Ŝlosilo`).
- **Never put an infinitive or finite verb inside a compound:** *Presklavo* (use the root *pres-* directly), *fermobutono* (not *fermu-butono*).
- **Cap at three roots** in UI text; split longer concepts with *de*, *por*, or an adjective (*agordoj de muzikbiblioteko*, not *muzikbibliotekagordoj*).

| en-US source | Esperanto |
|---|---|
| bi-directional | dudirekta |
| auto-correct | aŭtomata korektado |
| read-write | legebla kaj skribebla |
| sign in / sign out | ensaluti / elsaluti |
| upload / download | alŝuti / elŝuti |

**Code keywords, identifiers, and placeholders**

Keep programming-language keywords (Dart, Rust, SQL, JSON keys) and ARB placeholder names (`{fileName}`, `{count}`) strictly untranslated and exact. In documentation examples where a sample identifier is translated for readability, keep identifiers ASCII-only without supersigned letters (`miaTeksto`, not `miaĈeno`).

### 4.1.7 Conjunctions

Starting a sentence with *Kaj*, *Sed*, or *Do* is natural in conversational Esperanto and matches Rune's relaxed voice. Avoid heavy connectors (*Konsekvence*, *Krom tio necesas mencii, ke*, *Malgraŭ la fakto, ke*) where a simple conjunction works.

| en-US source text | Heavy / formal Esperanto | Natural Rune Esperanto |
|---|---|---|
| That is to say, you can enter the folder path in the box above or select Browse to find it. | Tio estas, vi povas entajpi la vojon de la dosierujo en la supran tekstujon aŭ alklaki Foliumi por serĉi ĝin. | Do vi povas tajpi la vojon de la dosierujo en la supran kampon aŭ elekti Foliumi por serĉi ĝin. |
| And finally, we need a few details about the new media server you want to connect to… | Fine, estas necese, ke ni ekhavu kelkajn informojn pri la nova plurmedia servilo, al kiu vi volas konektiĝi… | Kaj fine ni bezonas kelkajn detalojn pri la nova servilo, al kiu vi volas konektiĝi… |
| And, in some cases, the player can automatically use the audio codecs already installed on your computer. | Krom tio, en kelkaj okazoj, la reproduktilo kapablas aŭtomate utiligi la sonkodekojn, kiuj estas instalitaj en via komputilo. | Kaj foje la reproduktilo povas aŭtomate uzi la sonkodekojn jam instalitajn en via komputilo. |

### 4.1.8 Loanwords and root adoption

When encountering a new English computing or audio term with no locked entry in [Section 6](#6-rune-music-and-media-player-domain-glossary), choose an Esperanto equivalent in this priority order:

1. **Transparent derivation (preferred):** Build from *Fundamento* or official roots (*cache* → *kaŝmemoro*, *browser* → *retumilo*, *playlist* → *ludlisto*).
2. **Established analogy:** Follow an existing Esperanto pattern (*bookmark* → *legosigno*, *cover wall* → *kovrilmuro*).
3. **Community consensus:** Check Komputeko, PIV 2026+, and Mozilla/GNOME/LibreOffice Esperanto translations.

If a loan root is genuinely unavoidable, adapt its spelling to Esperanto with the noun ending *-o* (*kodeko*, *blogo*) and verify it does not collide with an existing root. Keep unadapted English words only for proper names, trademarks, or literal protocol keywords (enclosed in quotation marks in running text, e.g., *Tipo de “ping”*).

| en-US source | Esperanto | Comment |
|---|---|---|
| Web | la reto, la TTT | Derived from *reto*; *TTT* (*tut-tera teksaĵo*) for the World Wide Web. Never *veb*. |
| cache | kaŝmemoro | Transparent compound (*kaŝi* + *memoro*). |
| firewall | fajroŝirmilo | Established transparent compound. |
| cookie | kuketo | Established term (Firefox, Komputeko). |
| tablet | tabulkomputilo | Transparent compound; avoid *tableto* ("small table"). |

### 4.1.9 Localizing colloquialism, idioms, and metaphors

Esperanto has its own idioms (such as Zamenhof's *Proverbaro Esperanta*), but international readers often do not share national-language idioms:

- Translate the **intended meaning** in plain, warm Esperanto rather than calquing an English idiom (*tio estas peco de kuko* is unintelligible to most speakers).
- Omit decorative colloquialisms if removing them keeps the message clearer.

| en-US source | Esperanto |
|---|---|
| Thanks, you're all done and your library is ready to go. | Dankon! Ĉio estas farita, kaj via biblioteko pretas por uzo. |
| It's a piece of cake. | Tio estas tre facila. |

### 4.1.10 Nonbreaking spaces

Use a real Unicode nonbreaking space (`U+00A0`) between elements that must stay on the same line, and a real narrow nonbreaking space (`U+202F`) as the thousands separator in numbers:

- Between *ĉapitro*, *paĝo*, *aneksaĵo* (or their abbreviations) and the following number or letter: `ĉap. 3`, `p. 12`.
- Between a number and its unit or currency symbol: `10 MB`, `25 °C`, `15 €`, `44,1 kHz`. The percent sign is the exception—no space before `%` (`50%`, see [4.1.11](#4111-numbers-dates-and-times)).
- As the thousands separator (narrow nonbreaking space `U+202F`, matching CLDR `eo`): `10 000 000`.
- Between an abbreviated title and a name: `s-ro Zamenhof`, `d-ro Wennergren`.
- Between short multi-word product names that should not wrap awkwardly: `Windows 11`, `macOS 15`.

> Note: In Flutter `.arb` files and Markdown documentation, insert real UTF-8 `U+00A0` / `U+202F` characters directly (or `\u00A0` / `\u202F` escapes in JSON/ARB when visual clarity in source diffs is needed).

### 4.1.11 Numbers, dates, and times

In non-technical Esperanto prose, numbers from one to ten and single-word round numbers (*dek*, *cent*, *mil*) are usually spelled out (*kvar diskoj*). Multi-word numbers (*dek ok*, *kvardek ses*) and technical values, counts, percentages, durations, sample rates, bitrates, and dates use numerals. In UI strings, follow the source numeral style.

**Number format**

| Element | Esperanto convention | Example |
|---|---|---|
| Decimal separator | comma | `3,14` |
| Thousands separator | narrow nonbreaking space (`U+202F`); may be omitted for 4-digit numbers | `10 000 000`; `2500` |
| Percent | no space before `%` (CLDR `eo`) | `50%` |
| Currency | amount, nonbreaking space (`U+00A0`), symbol (CLDR `eo`) | `10,50 €` |
| Units | amount, nonbreaking space (`U+00A0`), symbol | `10 MB`, `320 kbps`, `44,1 kHz` |
| Version numbers | keep the period | `versio 4.2` |
| Ordinals | figure + hyphen + *-a* | `1-a`, `2-a`, `21-a` |

Never use a period as a thousands separator—international readers will misread it as a decimal point.

**Plurals with numbers (CLDR / ICU rule vs. literary prose)**

Under the **Unicode CLDR / ICU software plural rule** for `eo`, there are two categories: `one` (`n = 1`, including `1,0`) and `other` (all other values, including `0`, decimals ≠ `1`, and `≥ 2`). Software strings therefore use the plural *-j* for zero and non-unit decimals: `0 dosieroj`, `1 dosiero`, `1,5 gigabajtoj`, `2 dosieroj`.

> Note: In literary prose, PMEG also permits the singular after `0` and quantities `< 1` (*0,5 gigabajto*). In Rune's UI and `.arb` strings, always follow the CLDR / ICU `one` / `other` plural mechanism—never write `dosiero(j)` or `trako(j)`.

**Dates and times**

| Element | Esperanto convention | Example |
|---|---|---|
| Full date | weekday, *la* + ordinal day + *de* + month + year | `vendredo, la 11-a de decembro 2026` |
| Date as adverbial | accusative *-n* on the day | `Ni renkontiĝos la 11-an de decembro.` |
| Long date | ordinal day + *de* + month + year | `11-a de decembro 2026` |
| Short date (CLDR `eo`) | `yy-MM-dd` (actual CLDR `eo` short format) | `26-12-11` |
| Short date (Rune ISO override) | `yyyy-MM-dd` (explicit override when 4-digit years are desired) | `2026-12-11` |
| Time | 24-hour clock with colon | `14:30`; *je 14:30* (spelled out: *je la 14-a horo kaj 30 minutoj*) |
| Days of the week | lowercase | `lundo, mardo, merkredo, ĵaŭdo, vendredo, sabato, dimanĉo` |
| Months | lowercase (see note in [4.1.5](#415-capitalization)) | `januaro, februaro, marto, aprilo, majo, junio, julio, aŭgusto, septembro, oktobro, novembro, decembro` |

The CLDR abbreviations for weekdays are *di, lu, ma, me, ĵa, ve, sa* and for months *jan, feb, mar, apr, maj, jun, jul, aŭg, sep, okt, nov, dec*. The week starts on Monday unless the user's system settings override it.

> **Flutter `en_EO` runtime caveat:** Because Rune stores Esperanto under `en_EO` (due to Flutter issue #72422), `Intl` date and number formatters fall back to `en` conventions unless `'eo'` is passed explicitly as the locale argument. See [5.5.3](#553-flutter-arb-icu-messageformat-and-notices).

### 4.1.12 Prepositions

Choose the Esperanto preposition that matches the grammatical relation rather than copying the English preposition literally:

| English | Esperanto | Example |
|---|---|---|
| with (instrument) | per | Ludi per Rune |
| with (together with) | kun | Kunhavigi kun amikoj |
| of (quantity) | da | multe da trakoj, 2 GB da spaco |
| of (relation) | de | la nomo de la ludlisto |
| about | pri | Pri Rune |
| for (purpose) | por | Agordoj por aŭdio |
| to (direction) | al | Elsendi al aparato |
| until | ĝis | ĝis la 5-a de majo |
| (general / time) | je | je 14:30 (spelled out: *je la 14-a horo kaj 30 minutoj*; use *je* only when no specific preposition fits) |

Don't coordinate two verbs that take different prepositions over a single shared complement:

| en-US source | Esperanto |
|---|---|
| You can connect to or disconnect from the server at any time. | (Incorrect) Vi povas konektiĝi al aŭ malkonektiĝi de la servilo iam ajn.<br>(Correct) Vi povas konektiĝi al la servilo aŭ malkonektiĝi de ĝi iam ajn. |

**The accusative of direction**

After place prepositions (*en*, *sur*, *sub*, *antaŭ*, *malantaŭ*, *super*), add accusative *-n* to express movement *into* or *onto* a location; omit *-n* for static location:

| en-US source | Esperanto |
|---|---|
| Move the track into the Favorites folder. | (Incorrect) Movu la trakon en la dosierujo Ŝatataj.<br>(Correct) Movu la trakon en la dosierujon Ŝatataj. / Movu la trakon al la dosierujo Ŝatataj. |
| The track is in the Favorites folder. | (Correct) La trako estas en la dosierujo Ŝatataj. |

When in doubt, *al* (which never takes *-n*) is always clear for direction. Prefer simple prepositions (*pri*, *per*, *por*) over heavy prepositional phrases (*koncerne al*, *pere de*, *kun la celo de*).

### 4.1.13 Pronouns

Address the listener directly with **vi** (never archaic *ci*). Because *vi* is both singular and plural and carries no formality distinction, warmth comes from everyday wording rather than pronoun choice.

- Use first person (*mi*, *mia*) when a UI control speaks from the listener's perspective (*Mia biblioteko*, *Memori min*).
- Use second person (*vi*, *via*) when Rune guides the listener (*Elektu vian bibliotekon*).
- Use *ni* when Rune speaks as a team (*Post la restarto ni daŭrigos de tie, kie vi haltis*).
- Use *oni* for general agentless statements (*Oni ne povas malfari tiun ĉi agon*), preferring *vi* in direct instructions.

| Stiff / third-person Esperanto | Natural Rune Esperanto |
|---|---|
| Uzantoj povas determini, kiam la novaj ĝisdatigoj estu instalataj. | Vi povas decidi, kiam instali novajn ĝisdatigojn. |
| Tiu ĉi agordo provizas la plej bonan vidaĵon por la uzantoj. | Tiu ĉi agordo donas al vi la plej bonan vidaĵon. |

**Demonstratives (locked Rune standard)**

Both *tiu ĉi* and *ĉi tiu* are grammatical in Esperanto, but mixing them in one product looks inconsistent. Following Mozilla `eo`, Rune standardizes on **`tiu ĉi`** / **`tio ĉi`** everywhere—never mix with *ĉi tiu* / *ĉi tio*.

**Reflexive *si***

Third-person reflexive *si* (*sin*, *sia*) refers back to the subject of the same clause: *Rune aŭtomate ĝisdatigas sin* (updates itself), not *ĝisdatigas ĝin* (updates something else). See also [4.1.3](#413-adjectives).

### 4.1.14 Punctuation

Esperanto uses standard Latin punctuation with no inverted opening marks and no space before `.`, `,`, `:`, `;`, `?`, `!`, or `…`.

**Bulleted lists**

- Full-sentence items start with a capital letter and end with a period.
- Items that complete one introductory sentence start lowercase, take commas or semicolons, and end with a period on the final item.
- Short phrase/label items start with a capital letter and take no ending period.

**Comma**

Always place a comma before subordinate clauses introduced by *ke*, *kiu*, *kio*, *kie*, *kiam*, *kiel*, *ĉar*, *se*, *ĉu*, *por ke*, *kvankam*, and *ĝis*, and after a leading subordinate clause. Do not place a comma before *kaj* or *aŭ* joining two words or short phrases.

| Correct | Incorrect |
|---|---|
| Certiĝu, ke la servilo funkcias. | Certiĝu ke la servilo funkcias. |
| Se vi fermos la fenestron, la ŝanĝoj perdiĝos. | Se vi fermos la fenestron la ŝanĝoj perdiĝos. |

**Colon**

Use a colon with no preceding space to introduce a list, explanation, or value. Never put trailing colons on standalone UI field headers or settings titles.

**Dashes and hyphens**

- **Hyphen (*dividostreko*, `-`):** Used in compounds with foreign names, acronyms, numbers, or `ĉi`-adverbs (*Rune-aparato*, *FLAC-dosiero*, *USB-pordo*, *64-bita*), in omission abbreviations (*s-ro*, *n-ro*), and in figure ordinals (*la 3-a*, *la 3-an*). Prefer splitting long phrases with *inter* or *de* over hyphenated chains (*rilato inter kvalito kaj prezo*).
- **En dash (*ĝis-streko*, `–`) and minus sign (`−`, `U+2212`):** Use the real minus sign `−` for negative numbers (no space after: `−18 °C`) and subtraction (spaced: `3 − 2`). Use an unspaced en dash for ranges (`paĝoj 204–206`, `trakoj 1–12`).
- **Pause dash (*haltostreko*):** Don't copy unspaced English em dashes (`—`). Use a spaced en dash (` – `) or, better in UI copy, rephrase with a comma, colon, or parentheses.

**Ellipses (`…`, `U+2026`)**

Use the single Unicode ellipsis character `…` (`U+2026`) with **no preceding space**, even if the English source has a space before `...`.

| en-US source | Esperanto | Comment |
|---|---|---|
| Connecting, please wait … | Konektado… | No space before ellipsis; omit *bonvolu*. |
| Loading... | Ŝargado… | Use a noun in *-ado*, never subjectless *Ŝargas…* (see [4.1.15](#4115-sentence-fragments)). |

Keep `…` on menu commands only when additional user input is required before the action runs (*Importi el dosiero…*), and omit it when referring to that command in prose.

**Period**

Never use two spaces after a period. End complete sentences, dialog bodies, and error messages with a period; omit periods on buttons, titles, labels, and short list items. Never put a period after unit symbols (`MB`, `kHz`).

**Quotation marks**

Unicode CLDR `eo` defines **curly double quotes (`“ ”`)** as primary quotation marks and **curly single quotes (`‘ ’`)** for nested quotations inside quotations. (Mozilla `eo` and some community guides use guillemets `« »` as an alternative, though `« »` is not CLDR's alternate form.)

In Rune, use `“ ”` for normal quotations and `‘ ’` for nested quotations, with no spaces inside the quotation marks. Place sentence-ending periods outside the closing quote unless the period belongs to the quoted sentence itself.

| en-US source | Esperanto |
|---|---|
| Try another name, or select "Show Available Libraries" to view suggestions. | Provu alian nomon aŭ elektu “Montri disponeblajn bibliotekojn” por vidi proponojn. |

**Parentheses**

Do not insert spaces between parentheses and the text inside them.

### 4.1.15 Sentence fragments

Short fragments work well in UI labels, headers, and status text when built as nouns (often in *-ado*) or infinitives. **Never** use a subjectless finite verb (`*Ŝargas…*`, `*Atendas…*`, `*Akiras…*`) or a standalone adverbial participle (`*Rekonektante…*`, `*Pariĝante…*`) as a status line.

| en-US source text | Full sentence | Preferred UI fragment |
|---|---|---|
| Follow the steps below. | Sekvu la paŝojn sube. | Faru jene |
| Get more information | Ricevi pli da informo | Pli da informo |
| Reading files… | La reproduktilo legas la dosierojn… | Legado de dosieroj… |
| Reconnecting… | Ni rekonektiĝas… | Rekonektado… (never *Rekonektante…*) |

### 4.1.16 Verbs, moods, and transitivity

**Simple tenses**

Esperanto has three simple tenses (*-as*, *-is*, *-os*). Prefer simple tenses over heavy compound participle tenses (*estas instalinta*, *estis finita*, *estos fininta*). Unlike English, Esperanto uses the future tense in future *kiam* and *se* clauses (*Kiam la skanado finiĝos…, la albumoj aperos*), or simple present for habitual truths.

| en-US source text | Heavy compound tense | Natural Rune Esperanto |
|---|---|---|
| After you finish scanning the library, the tracks appear in the list. | Post kiam vi estos fininta la skanadon de la biblioteko, la trakoj estos aperintaj en la listo. | Post kiam vi finos skani la bibliotekon, la trakoj aperos en la listo.<br>Post la skanado de la biblioteko la trakoj aperas en la listo. |
| It is likely that the server was set to the wrong port. | Estas probable, ke la servilo estis agordita al malĝusta pordo. | Verŝajne la servilo havas malĝustan pordon. |

**Volitive (*-u*) and conditional (*-us*)**

Esperanto has no separate subjunctive mood; its functions are handled by the **volitive (*-u*)** and the **conditional (*-us*)**. Omitting *-u* in purpose or necessity clauses is a common error in translations from English:

- Always use *-u* after *por ke* ("so that"): *Restartigu Rune, por ke la ŝanĝoj efiku.* (not *efikas*).
- Always use *-u* after verbs and expressions of wanting, requesting, requiring, or necessity + *ke*: *Necesas, ke la dosiero estu fermita.* *Ni rekomendas, ke vi faru sekurkopion.*
- Use conditional *-us* only for unreal or hypothetical conditions, in both clauses: *Se vi konservus la ludliston, vi ne perdus la ŝanĝojn.*
- Use future *-os* (not *-us*) for real, possible future conditions: *Se vi fermos la fenestron, la ŝanĝoj perdiĝos.*

| en-US source | Esperanto (correct) | Esperanto (incorrect) |
|---|---|---|
| Restart Rune so the changes take effect. | Restartigu Rune, por ke la ŝanĝoj efiku. | Restartigu Rune, por ke la ŝanĝoj efikas. |
| The server requires that you change your password. | La servilo postulas, ke vi ŝanĝu vian pasvorton. | La servilo postulas, ke vi ŝanĝas vian pasvorton. |

**Verb forms in the UI**

Follow standard open-source Esperanto UI conventions (Mozilla, GNOME, LibreOffice):

- **Infinitive (*-i*)** for software commands, buttons, menu items, and actions directed *at Rune*: *Konservi*, *Malfermi dosieron*, *Nuligi*, *Ekigi vagadon*.
- **Volitive (*-u*)** when Rune instructs *the user* to do something: *Tajpu vian pasvorton.*, *Elektu dosierujon.*, *Reprovu.*
- **Nouns (*-o* or *-ado*)** for titles, section headers, and ongoing status messages: *Elŝutoj*, *Ŝargado…*, *Skanado…*, *Malduobligado…*.

**Transitivity (*-igi* / *-iĝi*) and passives**

Every Esperanto verb root is inherently either transitive or intransitive. English verbs that are both (*close*, *start*, *change*, *connect*, *play*) require *-igi* (make transitive) or *-iĝi* (make intransitive). Always verify transitivity in PIV, and **never** attach passive participles (*-ata*, *-ita*) to intransitive or *-iĝi* verbs (*okazata* and *malfermiĝita* are ungrammatical).

| en-US source | Esperanto | Comment |
|---|---|---|
| The window closes. / Close the window. | La fenestro fermiĝas. / Fermu la fenestron. | *fermi* is transitive. |
| The update starts. / Start the update. | La ĝisdatigo komenciĝas. / Ekigu la ĝisdatigon. | *komenci* is transitive; in Rune UI, prefer *ekigi* for starting/initiating an action. |
| The settings changed. | La agordoj ŝanĝiĝis. | *ŝanĝi* is transitive; *La agordoj ŝanĝis* is incorrect. |
| Rune restarts. / Restart Rune. | Rune restartas. / Restartigu Rune. | *starti* is intransitive; use *restartigi* for the transitive action. |
| The track is playing. | La trako ludiĝas. | *ludi* is transitive; use *ludiĝas* for intransitive playback. |

---

# 5 Localization considerations

Localization adapts text to the target language's grammar, typography, and cultural conventions. For Esperanto, the audience is international: keep examples, currencies, and references globally neutral while giving Rune the natural look and feel of software authored natively in Esperanto.

## 5.1 Accessibility

Follow [3.2 Accessibility](#32-accessibility) for Unicode diacritics, clear labels, and input-neutral verbs. Note that few screen readers include a native Esperanto voice, so never promise voice-input or read-aloud features in Esperanto unless they genuinely support Esperanto.

## 5.2 Products, features, and version strings

Product and protocol names are usually trademarked and remain untranslated (*Rune*, *Subsonic*, *AirPlay*, *Chromecast*, *Last.fm*, *Windows*, *macOS*, *Linux*, *Android*). When a product phrase contains a preposition, translate the preposition (*Rune por Windows*, *Aldonaĵo por Subsonic*).

Keep product names in their original spelling without Esperanto endings; attach grammar through a hyphenated noun or classifier (*la Rune-agordoj*, *la Windows-versio*). Remember Rune's product-naming rule: **never call Rune an app (*aplikaĵo* / *apo*)**—always use **Rune** or **reproduktilo** (*Rune-reproduktilo* for "Rune Player").

**Feature names**

Localized feature names use sentence-style lowercase unless treated as a standalone proper name (*la vagada reĝimo*, *la biblioteka listo*, *Kovrilmuro*).

**Version numbers and copyright strings**

Version numbers always keep periods, even though Esperanto uses a decimal comma (`Versio 4.2`). Always translate copyright notices:

| en-US source | Esperanto |
|---|---|
| © 2026 Rune Player Developers. All rights reserved. | © 2026 Programistoj de Rune-reproduktilo. Ĉiuj rajtoj rezervitaj. |

## 5.3 Frequent errors and conflictive terms

Avoid these common false friends, needless English loans, and machine-translation calques:

| Avoid | Recommended Esperanto | Reason / Explanation |
|---|---|---|
| selekti | elekti | *Elekti* is a Fundamental root covering "select". |
| printi, printilo | presi, presilo | Established terms. |
| kliki, kliko | elekti (general), alklaki (mouse) | *Alklaki* is transitive; prefer input-neutral *elekti* in general UI (see [3.2](#32-accessibility)). |
| fajlo | dosiero | Established term. |
| foldero, teko | dosierujo | Established term. |
| brovsero, retesplorilo | retumilo | Established term (Firefox, Komputeko). |
| paĝosigno, bukmarko | legosigno | Established term. |
| daŭnlodi, ŝuti malsupren | elŝuti | Established term. |
| aplo, apo | aplikaĵo (external apps only); **Rune** / **reproduktilo** (for Rune) | Never call Rune an *aplikaĵo* or *apo* (see [2.1.2](#212-word-choice)). |
| datenoj | datumoj | Standard computing term in PIV and Komputeko. |
| ludilo (bare, for player) | reproduktilo | Bare *ludilo* means "toy" in PIV. |
| ĵeti (for media cast) | elsendi / elsendo | *Ĵeti* means "to throw". |
| bukedo (for S3 bucket) | sitelo | *Bukedo* means "bouquet of flowers". |
| modo (for UI mode) | reĝimo | *Modo* means "fashion". |
| Viva (for live recordings) | koncertaj | *Viva* means "alive". |
| engaĝiĝo (for Git commit) | enmeto | *Engaĝiĝo* means personal commitment/betrothal. |
| demando (for filter query) | serĉomendo | *Demando* means "question". |
| maldublig- | malduobligi / malduobligado… | *Maldubl-* is a typo meaning "un-doubt". |
| ŝarĝi (for loading data) | ŝargi | *Ŝarĝi* = load cargo/burden; *ŝargi* = load data/files (Komputeko). |
| savi (for saving files) | konservi | *Savi* = rescue from danger. |
| enŝalti / ebligi (for toggles) | ŝalti / malŝalti | *Enŝalti* is a calque; *ŝalti/malŝalti* is standard. |
| implicita (for default) | norma | *Implicita* means "implicit". Lock *norma* across Rune. |
| eventuala (for eventual) | fina, posta | False friend: *eventuala* means "possible". |
| kontroli (for control) | regi, stiri | False friend: *kontroli* means "check, verify". |
| aktuala (for actual) | vera, efektiva | False friend: *aktuala* means "current, topical". |
| fidata (for trusted) | fidinda | Standard derivation for "trustworthy/trusted". |
| Pauzi | Paŭzi | Missing breve on `ŭ`. |
| Ŝargas… / Rekonektante… | Ŝargado… / Rekonektado… | Avoid subjectless finite verbs and standalone `-ante` fragments (see [4.1.15](#4115-sentence-fragments)). |
| ĝi (for a person) | tiu, la persono, ili (or *li* / *ŝi* only when known) | See [3.1](#31-avoid-gender-bias). |

**a) Check, verify, confirm, ensure (*kontroli*, *konfirmi*, *certiĝi*, *certigi*)**

- *kontroli*: check or verify whether something is correct, present, or valid (*Kontrolu, ĉu la retkablo estas konektita.*).
- *konfirmi*: formally confirm or approve an action, password, or identity (*Konfirmi forigon*).
- *certiĝi*: make sure yourself (*Certiĝu, ke la servilo funkcias.*).
- *certigi*: guarantee or ensure a result (*Rune certigas, ke la datumoj restas sekuraj.*).

| en-US source | Esperanto |
|---|---|
| Check that the network cable is connected. | (+) Kontrolu, ĉu la retkablo estas konektita. |
| Verifying library integrity (step {current} of {total})… | (−) Konfirmado de biblioteka integreco (etapo {current} el {total})…<br>(+) Kontrolado de biblioteka integreco (etapo {current} el {total})… |
| Verify that files are written correctly to disk. | (−) Certigi, ke la dosieroj estas ĝuste skribitaj al disko.<br>(+) Kontroli, ĉu la dosieroj estas ĝuste skribitaj al disko. |

**b) Ignore**

Avoid translating every "ignore" mechanically as *ignori* ("deliberately disregard"). Choose *preterlasi* (skip), *ne atenti* (disregard), or *ne konsideri* (exclude from consideration) by context:

| en-US source | Esperanto | Comment |
|---|---|---|
| Ignore this error during scan | (+) Preterlasi tiun ĉi eraron dum skanado | *Preterlasi* fits skipping an error. |
| Ignore leading "The" when sorting | (+) Ne konsideri komencan artikolon dum ordigo | Clearer than *Ignori komencan artikolon*. |
| Duplicate track {fileName} was ignored during scan. | (+) La duobla trako {fileName} estis preterlasita dum skanado. | Uses natural *preterlasita* for skipped duplicate files. |

**c) Occurrence**

Use *apero* (one appearance in text/search) or *okazo* (one instance/event), not *okazaĵo*: `(+) Nombro de aperoj`, not `(−) Nombro de okazaĵoj`.

**d) Transitive and intransitive verbs**

Verify every verb root in PIV (see [4.1.16](#4116-verbs-moods-and-transitivity)):

| (−) Incorrect | (+) Correct |
|---|---|
| La programo ĝisdatiĝas la datumojn. | La programo ĝisdatigas la datumojn. |
| La skanado komencis. | La skanado komenciĝis. |
| La biblioteko ŝanĝis. | La biblioteko ŝanĝiĝis. |

## 5.4 Trademarks

Never translate or Esperantize third-party trademarks (*Windows*, *macOS*, *Linux*, *Android*, *Subsonic*, *AirPlay*, *Chromecast*, *S3*)—never write *Vindoza*, *Subsona*, or *Windows-o*. Inflect through a hyphenated Esperanto noun (*la Windows-agordoj*, *la Subsonic-servilo*).

## 5.5 Software considerations

### 5.5.1 Arrow keys

Arrow keys move focus among controls within a group (`Supren`, `Malsupren`, `Maldekstren`, `Dekstren`). See [5.5.5 Keys](#555-keys).

### 5.5.2 Error messages

Apply Rune's warm, clear, non-blaming voice to error messages: state what happened and what the listener can do next.

| en-US source | Esperanto |
|---|---|
| Oops, that can't be blank… | Ho ve, tio ne povas resti malplena… |
| Not enough memory to complete this action. | Ne estas sufiĉe da memoro por fini tiun ĉi agon. |

**Syntax and punctuation**

- Separate the problem statement and the recovery step with periods (not semicolons or colons).
- Omit English exclamation marks in error messages (*La operacio malsukcesis.*, not *La operacio malsukcesis!*).
- Prefer impersonal forms (*Ne eblas…*, *-iĝi*, or naming the cause as subject) over blaming the user with repeated *vi*.
- Keep the verb *esti* or an adjective-verb (*validas*, *disponeblas*, *mankas*) in full sentences; omit *esti* only in terse labels.

| en-US source | Esperanto |
|---|---|
| The disk is full. You cannot save this file. | La disko estas plena. Ne eblas konservi la dosieron. |
| No audio device is selected. Select OK to go back and choose an audio device. | Neniu sonaparato estas elektita. Elektu Akcepti por reiri kaj elekti sonaparaton. |
| The specified server address is invalid. | La indikita serviladreso ne validas. |
| This command is not available. | Komando ne disponebla. (label) / Tiu ĉi komando ne disponeblas. (sentence) |

**Standard error phrases**

| English | Esperanto pattern | Example |
|---|---|---|
| Cannot … / Unable to … | Ne eblas … | Ne eblas malfermi la dosieron {fileName}. |
| Could not … (past action) | Ne eblis … | Ne eblis konektiĝi al la servilo. |
| Failed to … / … failed | … malsukcesis. / Ne eblis … / Eraro dum … | La konekto malsukcesis. / Eraro dum la skanado de la biblioteko. |
| … occurred | (omit when possible) / Okazis eraro | Skriberaro. / Eraro dum la rekonekto de {source} al {target}. |
| Not enough memory / space | Ne sufiĉas memoro / Ne estas sufiĉe da spaco… | Ne estas sufiĉe da spaco en la disko. |
| … is not available | … ne disponeblas. | Tiu ĉi funkcio ne disponeblas. |
| … not found | … ne troviĝis. / Ne eblas trovi la [noun] {placeholder}. | Ne troviĝis la dosiero {fileName}. |
| … is invalid | … ne validas. (avoid *malvalida*) | La pasvorto ne validas. |

### 5.5.3 Flutter ARB, ICU MessageFormat, and notices

Rune localizes its UI with Flutter `gen-l10n` `.arb` files (`lib/l10n/intl_en.arb` as the template and `lib/l10n/intl_en_EO.arb` for Esperanto).

**1. Flutter ARB `{placeholder}` syntax**

- Keep `{placeholder}` names identical to `lib/l10n/intl_en.arb` (exact spelling and camelCase). Never translate placeholder names or drop braces.
- Because a bare `{placeholder}` cannot take the Esperanto accusative *-n* or plural *-j*, always **frame object placeholders with a classifier noun** carrying the case ending, or place them after a preposition:

| en-US ARB string | Esperanto (correct) | Esperanto (avoid) |
|---|---|---|
| `"Cannot find {location}."` | `"Ne eblas trovi la lokon {location}."` | `"Ne eblas trovi {location}."` |
| `"Failed to play {library}."` | `"Ne eblis ludi la bibliotekon {library}."` | `"Ne eblis ludi {library}."` |
| `"Cannot open {fileName}."` | `"Ne eblas malfermi la dosieron {fileName}."` | `"Ne eblas malfermi {fileName}."` |

**2. ICU `plural` syntax (never use `#`)**

- Match the ICU plural branches used in the English template (`=1` / `one` and `other`, plus `=0` if present).
- **Never use `#`** inside Flutter ARB plural branches—always repeat the explicit `{count}` placeholder so Dart `gen-l10n` formats it reliably:

```json
"trackCount": "{count, plural, =1{1 trako} other{{count} trakoj}}",
"selectedFiles": "{count, plural, =1{1 elektita dosiero} other{{count} elektitaj dosieroj}}"
```

**3. `@key` metadata hygiene**

- Keep all `@key` metadata blocks (descriptions, placeholder types) strictly in the template file `lib/l10n/intl_en.arb`.
- Keep **zero `@key` metadata blocks** in `lib/l10n/intl_en_EO.arb` (matching Rune's other non-template locale files).

**4. Flutter `en_EO` runtime caveat**

- Because Flutter does not ship built-in `MaterialLocalizations` for `eo` (Flutter issue #72422), Rune stores Esperanto in `lib/l10n/intl_en_EO.arb` with `"@@locale": "en_EO"`.
- As a result, Dart's `Intl` date and number formatters fall back to `en` formatting at runtime unless `'eo'` is passed explicitly as the locale parameter. Keep this in mind when testing formatted dates, decimal commas, and thousands separators.

**5. Rune dialog and notice rules (`no_toast`)**

- Per Rune's `AGENTS.md`, Rune enforces the `no_toast` custom lint rule: the UI **never** uses `InfoBar`, `displayInfoBar`, or `SnackBar`.
- Errors and user-facing info are presented in dialogs (`showInformationDialog`, `showErrorDialog`), and background notifications go through `NoticeQueue`.
- Author error and info strings as clear, complete dialog sentences (with a concise title and a helpful body ending in a period) rather than cryptic toast fragments.

### 5.5.4 Keyboard shortcuts and access keys

- **Access keys (*alirklavo*):** Underlined mnemonic letters activated with `Alt`. Localize them to match a letter in the Esperanto label, prioritizing the first letter of important commands. **Never** use supersigned letters (`ĉ`, `ĝ`, `ĥ`, `ĵ`, `ŝ`, `ŭ`) as access keys, since most physical keyboards lack dedicated keys for them. If no letter in the label is available, append an ASCII letter in parentheses (*Malfermi dosieron (F)*).
- **Shortcut keys (*fulmoklavo* / *ordonklavo*):** Global or window key combinations such as `Stir+F` or `Stir+Z`. Keep the letter key identical to English; localize only the modifier names.

### 5.5.5 Keys

There is no standard Esperanto physical keyboard; listeners use keyboards labeled in English or their national language. Use clear, readable LibreOffice/Mozilla Esperanto key names below, and avoid cryptic clipped abbreviations such as *Viŝ*, *Enig*, or *Enm* (Komputeko cautions that opaque abbreviations confuse users who look at physical keycaps). In documentation, pair unfamiliar key names with the English keycap label on first mention (*la stirklavo (Ctrl)*).

| en-US key name | Esperanto key name |
|---|---|
| Alt | Alt |
| Backspace | Retropaŝo |
| Break | Haltiga klavo (or *Haltiga klavo (Break)*) |
| Caps Lock | Majuskla baskulo |
| Ctrl | Stir |
| Delete | Del (full: *Foriga klavo*) |
| Down Arrow | Malsupren |
| End | Fino |
| Enter | Enen (full: *Eniga klavo*) |
| Esc | Esk |
| Home | Komenco |
| Insert | Ins (full: *Enmeta klavo*) |
| Left Arrow | Maldekstren |
| Menu key | Menuoklavo |
| Num Lock | Nombra baskulo |
| Page Down | Paĝo malsupren |
| Page Up | Paĝo supren |
| Pause | Paŭzo |
| Print Screen | Presklavo |
| Right Arrow | Dekstren |
| Scroll Lock | Ruluma baskulo |
| Shift | Maj |
| Spacebar | Spacoklavo |
| Tab | Tabklavo |
| Up Arrow | Supren |
| Windows key | Win / Windows-klavo |

### 5.5.6 Numeric keypad

Avoid distinguishing numeric keypad keys from main keyboard keys unless a shortcut requires it; when needed, write *la klavo 5 de la nombra klavareto*.

### 5.5.7 Rune desktop and playback shortcuts

Esperanto keeps the English letter in shortcut combinations unchanged and localizes only the modifier key names (`Stir`, `Maj`, `Alt`, `Esk`). Where the operating system draws platform shortcut labels automatically (such as `Ctrl` / `⌘`), leave the platform-drawn label intact.

| Action (en-US) | Action (Esperanto) | Shortcut (Esperanto) |
|---|---|---|
| Play / Pause | Ludi / Paŭzi | Spacoklavo / Stir+P |
| Previous track | Antaŭa trako | Stir+Maldekstren |
| Next track | Sekva trako | Stir+Dekstren |
| Toggle queue | Baskuligi atendovicon | Stir+Q |
| Cover wall | Kovrilmuro | Alt+N |
| Lyrics | Kantoteksto | Alt+L |
| Toggle fullscreen | Baskuligi plenekranan reĝimon | F11 |
| Exit fullscreen / Close dialog | Eliri el plenekrana reĝimo / Fermi dialogon | Esk |
| Reset interface scale | Restarigi skalon | Stir+0 |
| Select all | Elekti ĉion | Stir+A |
| Copy / Paste | Kopii / Alglui | Stir+C / Stir+V |
| Undo / Redo | Malfari / Refari | Stir+Z / Stir+Maj+Z |

---

# 6 Rune music and media player domain glossary

Lock these canonical terms across all Rune UI strings, `.arb` entries, and documentation. Never mix synonyms for the same UI concept.

| English UI term | Canonical Esperanto | Notes & consistency rule |
|---|---|---|
| **Player** / **Rune Player** | **reproduktilo** / **Rune-reproduktilo** | Avoid bare *ludilo* ("toy"). **Never** call Rune an *aplikaĵo* or *apo*—always use **Rune** or **reproduktilo**. |
| **Track** | **trako** | Never mix with *kanto*; reserve **kantoteksto** for Lyrics. |
| **Lyrics** | **kantoteksto** | Distinct from *trako*. |
| **Playlist** | **ludlisto** | Standard across Komputeko / KDE. |
| **Queue** | **atendovico** | Always use *atendovico* for playback queues; reserve **vico** for table rows. |
| **Library** / **Library list** | **biblioteko** / **biblioteklisto** | Consistent across local and remote libraries. |
| **Mix** | **miksaĵo** | Consistent with Rune's Mixes feature. |
| **Roaming** | **vagado** (*Ekigi vagadon*) | Rune's discovery playback mode. |
| **Cast (media)** | **elsendi** / **elsendo** | **NEVER** use *ĵeti* ("throw"). |
| **Broadcast** | **dissendi** / **dissendado** | Distinct from targeted media casting (*elsendi*). |
| **Cover art** / **Album cover** / **Cover wall** | **kovrilbildo** / **albumkovrilo** / **kovrilmuro** | Never mix *kovrilarto*, *kovrila arto*, or *kovromuro*. |
| **Visualizer** | **vidigilo** | Standard in Rune. |
| **Playback** | **reproduktado** (UI label) / *ludado* (running prose) | Consistent with *reproduktilo*. |
| **Play** / **Pause** / **Stop** | **Ludi** / **Paŭzi** / **Haltigi** | Always include the breve `ŭ` in **Paŭzi** (never *Pauzi*). |
| **Shuffle** / **Repeat** | **Hazarda ordo** / **Ripeti** | Locked as *Hazarda ordo* in Rune to avoid colliding with **Mix** = *miksaĵo*. |
| **Theme** / **Mood** | **temo** / **etoso** | Keep strictly distinct (*temo* for UI appearance theme, *etoso* for musical mood). |
| **Tempo (BPM)** | **Taktrapido (BPM)** | Never *tempo*, which means "time". |
| **Settings** | **agordoj** | Avoid *konfiguro*. |
| **Default** | **norma** | Lock *norma* across Rune (avoid mixing *defaŭlta* / *apriora* / *implicita*). |
| **Folder** / **File** | **dosierujo** / **dosiero** | Never *teko*, *foldero*, or *fajlo*. |
| **Query** | **serĉomendo** | Never *demando* ("question"). |
| **Mode** | **reĝimo** | Never *modo* ("fashion"). |
| **Status** | **stato** | Avoid *statuso* / *kondiĉo*. |
| **Access** | **aliro** | Avoid *atingo* ("reach"). |
| **Storage** | **konservejo** | Distinct from RAM (*memoro*). |
| **Share** | **kunhavigi** | Consistent across Rune (prefer over *dividi*). |
| **Fingerprint (device)** | **fingrospuro** | Never mix with *fingropremo*. |
| **Credentials** | **akreditaĵoj** | Never mix with *akreditiloj*. |
| **Trusted** | **fidinda** | Never *fidata* / *fidita*. |
| **Bucket (S3)** | **sitelo** | **NEVER** use *bukedo* ("bouquet"). |
| **Deduplicate** | **malduobligi** / **malduobligado…** | Never the typo *maldublig-*. |
| **Recover** vs. **Reset** | **reakiri** vs. **restarigi** | Keep strictly distinct; never reuse *restarigi* for "recover". |
| **Ascending** / **Descending** | **kreskanta** / **malkreskanta** | Symmetric pair (avoid *pliiĝanta* + *malkreskanta*). |
| **Hostname** | **gastigantnomo** | Standard single compound. |
| **System tray** / **Tray icon** | **sistema pleto** / **pleta piktogramo** | Consistent across desktop platforms. |
| **Live (recordings)** | **koncertaj** | Never *Viva* ("alive"). |
| **Commit (Git)** | **enmeto** (*Dato de enmeto*) | Never *engaĝiĝo*. |
| **This (demonstrative)** | **tiu ĉi** / **tio ĉi** | Explicitly standardized over *ĉi tiu* / *ĉi tio* across Rune. |

---

> **Sources consulted**
>
> - Akademio de Esperanto: *Fundamento de Esperanto* (1905), *Oficialaj Aldonoj*, *Oficialaj Informoj* no. 6 (21 January 2007, *Pri apartaj teknikaj bezonoj rilate al niaj alfabeto kaj ortografio*), and Lingva Konsultejo response #50 (24 June 2020, *Kiam konvenas nek "li" nek "ŝi"*).
> - PMEG (v15.5, Bertilo Wennergren): orthography, capitalization (§35.5), numbers, dates, punctuation, dashes, abbreviations, transitivity, and verb moods.
> - PIV 2026+ (`vortaro.net`) and ReVo (`reta-vortaro.de`).
> - Komputeko (`komputeko.net`, E@I / UEA): computing terminology and key-name guidance.
> - Unicode CLDR `eo`: number symbols (`U+202F` thousands, decimal comma, `U+00A0` currency/unit spacing), `one`/`other` plural rules, short date `yy-MM-dd`, and `“ ”` / `‘ ’` quotation marks.
> - Mozilla `eo`, GNOME `eo`, LibreOffice `eo`, and KDE `eo` localization guides and strings.
> - Rune Player repository conventions (`AGENTS.md`, `lib/l10n/intl_en.arb`, `lib/l10n/intl_en_EO.arb`).
