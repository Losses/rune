# Rune Localization Style Guide: Esperanto

> This is the **Rune** localization style guide for Esperanto (`eo`, ISO 639-1; `epo`, ISO 639-2/3; ARB locale `intl_en_EO.arb`). It is independently authored and expanded for Rune based on the structure and conventions of the Microsoft Localization Style Guide for Spanish (Spain)—chosen as the skeleton among Microsoft's European guides because it covers every topic Esperanto needs (articles, compounds, gender, nonbreaking spaces, numbers, pronouns, the volitive *-u* mood, arrow keys, and frequent errors)—and is not an official Microsoft publication. Where Microsoft products or examples appear in illustrative tables, they serve as reference benchmarks; apply these rules to Rune's UI, documentation, and strings.
>
> Esperanto has no country variant; tags such as `eo-001` or Minecraft's `eo_uy` describe the same language.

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
    - 4.1.5 Capitalization
    - 4.1.6 Compounds
    - 4.1.7 Conjunctions
    - 4.1.8 Gender
    - 4.1.9 Localizing colloquialism, idioms, and metaphors
    - 4.1.10 Nonbreaking spaces
    - 4.1.11 Numbers
    - 4.1.12 Prepositions
    - 4.1.13 Pronouns
    - 4.1.14 Punctuation
    - 4.1.15 Sentence fragments
    - 4.1.16 Subjunctive
    - 4.1.17 Verbs
- 5 Localization considerations
  - 5.1 Accessibility
  - 5.2 Applications, products, and features
  - 5.3 Copilot predefined prompts
  - 5.4 Frequent errors and conflictive terms
  - 5.5 Trademarks
  - 5.6 Software considerations
    - 5.6.1 Arrow keys
    - 5.6.2 Error messages
    - 5.6.3 Keyboard shortcuts
    - 5.6.4 Keys
    - 5.6.5 Numeric keypad
    - 5.6.6 Shortcut keys
  - 5.7 Voice video considerations
    - 5.7.1 Pronunciation of English terms and acronyms
    - 5.7.2 Tone
    - 5.7.3 Video voice checklist

---

# 1 Welcome

Welcome to the **Rune** Localization Style Guide for Esperanto. This guide will help you localize Rune's UI, documentation, and related content in a way that reflects Rune's voice—adapted from Microsoft's voice principles.

Before you dive in:

- Make sure you understand the key tenets of Rune's voice (adapted from Microsoft voice).
- Familiarize yourself with the recommended style references in Esperanto.

Esperanto differs from the other languages in this family of guides in three ways that affect almost every topic below:

- **There is no national standard body or country market.** The norm is the *Fundamento de Esperanto* (1905), which the Declaration of Boulogne makes untouchable, plus the decisions of the Akademio de Esperanto. Beyond that, usage is described by reference grammars and dictionaries (PMEG, PIV) rather than prescribed by law.
- **The audience is international.** Readers have many different first languages. Avoid expressions that only make sense through English, French or any other national language, and prefer words built from established Esperanto roots, which every reader can analyze.
- **The alphabet has six letters with diacritics** (ĉ, ĝ, ĥ, ĵ, ŝ, ŭ). Always use the real Unicode letters in localized content. Surrogate spellings (*cx*, *ch*, *c^*) are only for technical contexts where Unicode is impossible; see 4.1.5 Capitalization and 4.1.6 Compounds.

## 1.1 Reference material

Unless this style guide or Microsoft Terminology - Globalization | Microsoft Learn provides alternative instructions, use the orthography, grammar and terminology in the following publications.

> Note: To our knowledge, Microsoft Terminology does not cover Esperanto. Wherever this guide points to it, use the project's approved glossary first, then the informative references below (Komputeko, and Transvision for terms already used in Mozilla products). Record new terms in the project glossary so that later translators can find them.

**Normative references**

Adhere to these normative references. When more than one solution is possible, consult the other topics in this style guide for guidance.

1. *Fundamento de Esperanto*, Zamenhof, L. L., Paris, Hachette, 1905 (Antaŭparolo, Gramatiko, Ekzercaro, Universala Vortaro), together with the *Oficialaj Aldonoj al la Universala Vortaro* published by the Akademio de Esperanto.
2. *Akademia Vortaro*, Akademio de Esperanto, online edition (akademio-de-esperanto.org). Lists the official roots. The Akademio's decisions and recommendations are published separately on the same site as *Oficialaj Informoj*; no. 6 (21 January 2007) concerns substitute spellings of the supersigned letters.
3. *La Plena Ilustrita Vortaro de Esperanto* (PIV). Online edition PIV 2026+: https://vortaro.net (the official PIV since November 2026). The 2020 edition (Sennacieca Asocio Tutmonda, Paris) remains available at https://2020.vortaro.net.
4. *Plena Manlibro de Esperanta Gramatiko* (PMEG), Wennergren, B., current online edition: https://bertilow.com/pmeg/.

**Informative references**

These sources may provide supplementary and background information.

1. *Reta Vortaro* (ReVo), online dictionary: https://reta-vortaro.de.
2. *Komputeko – Prikomputila terminokolekto*, Nevelsteen, Y., 2nd ed., Partizánske, Espero, 2012. Online: https://komputeko.net.
3. *Style Guide Esperanto (eo)*, Mozilla localization community: https://mozilla-l10n.github.io/styleguides/eo/. With Transvision (https://transvision.mozfr.org) for terms already used in Firefox.
4. *Plena Analiza Gramatiko de Esperanto* (PAG), Kalocsay, K. and Waringhien, G., 5th ed., Rotterdam, UEA, 1985.
5. Unicode CLDR locale data for `eo` (dates, numbers, quotation marks, list patterns): https://cldr.unicode.org.
6. Lingva Konsultejo of the Akademio de Esperanto (advisory service for usage questions).

---

# 2 Rune voice (adapted from Microsoft voice)

Rune's product personality comes through in our voice and tone—what we say and how we say it. Inspired by Microsoft's Fluent design and voice principles, Rune's user experience hinges on crisp simplicity.

Three principles form the foundation of our voice:

- **Warm and relaxed:** We're natural. Less formal, more grounded in honest conversations. Occasionally, we're fun. (We know when to celebrate.)
- **Crisp and clear:** We're to the point. We write for scanning first, reading second. We make it simple above all.
- **Ready to lend a hand:** We show users we're on their side. We anticipate their real needs and offer helpful information at just the right time.

Rune's voice targets a broad set of listeners and users, from audiophiles and power users to casual listeners. Although content might be different for different audiences, the core voice principles are the same. However, keeping the audience in mind is essential: use technical terms where precision is needed, and use common, everyday words for general consumer UI.

These key elements of Rune's voice extend across Rune content for all language locales. For each language, the specific choices in style and tone that produce this voice are different.

## 2.1 Choices that reflect Rune voice

Translating into Esperanto in a way that reflects Rune's voice means choosing words and grammatical structures that reflect the same style as the source text. It also means considering the needs of the audience and the intent of the text.

The general style should be clear, friendly and concise. Use language that resembles the Esperanto spoken at meetings, in clubs and in online communities, as opposed to the heavy, nominal style often found in technical and commercial texts. Esperanto readers value transparent word building: a word built from familiar roots (*elŝuti*, *retumilo*, *pasvorto*) is friendlier than a new international loan (*daŭnlodi*, *brovsero*).

When you are localizing source text written in Rune's voice, feel free to choose words that aren't standard translations if you think that's the best way to stay true to the intent of the source text.

Because Rune's voice uses a more conversational style, literally translating the source text may produce target text that is not relevant to customers. To guide your translation, consider the intent of the text and what the customer needs to know to successfully complete the task.

**IMPORTANT:** The sample translations which you will find in this style guide are NOT meant to be prescriptive samples of terminology. The correct and most updated terminology is in the project glossary (see 1.1 Reference material).

### 2.1.1 Flexibility

It's important for translators to modify or rewrite translated strings so that they are more appropriate and natural to Esperanto speakers. To do so, please try to understand the whole intention of the sentences, paragraphs, and pages, and then rewrite just like you are writing the contents yourselves. Esperanto's free word order and productive word building often allow a shorter sentence than the source; use them. Sometimes, you may need to remove any unnecessary contents.

| English example | Esperanto example |
|---|---|
| **Your cloud backpack for school**<br>Classes, homework, and exams can be stressful, but OneDrive makes it easy for you and your classmates to be productive from anywhere. | **Via lerneja vivo en la nubo**<br>Kun OneDrive vi kaj viaj samklasanoj povas labori de ie ajn. |
| **Be a presentation machine**<br>If you do a lot of presentations, OneDrive can help you access them and share them with clients. Keep your PowerPoint on OneDrive, and if your computer dies or goes missing, you can view your presentation using the PowerPoint Web App. Make last-minute edits from any device with a web browser, even if the computer doesn't have Office installed. | **Prezentu kiel spertulo**<br>Se vi ofte prezentas, OneDrive helpas vin malfermi viajn prezentaĵojn kaj dividi ilin kun klientoj. Konservu la PowerPoint-dosieron en OneDrive. Se via komputilo paneas aŭ perdiĝas, vi povas montri la prezentaĵon per PowerPoint por la reto. Faru lastminutajn ŝanĝojn per iu ajn aparato kun retumilo, eĉ se Office ne estas instalita. |

### 2.1.2 Word choice

**Terminology**

Use terminology from Rune's project glossary and established reference resources where applicable, for example key terms, technical terms, and product names. Prefer roots that appear in the *Fundamento* or among the official roots of the Akademio. Use newer roots (*neologismoj*) only when no established word or transparent derivation exists, and check them in PIV and Komputeko first. The Mozilla Esperanto team applies the same rule: "use only Fundamental, official and Zamenhofian roots, where possible."

**Short word forms and everyday words**

Source text written in US English following Rune's voice prefers the short, simple words spoken in everyday conversations. In English, shorter words are generally friendlier and less formal. Short words also save space on screen and are easier to read quickly. Precise, well-chosen words add clarity, but it is important to be intentional about using everyday words that customers are accustomed to.

Rune's voice in Esperanto can be conveyed through the use of short derived words and everyday words. Esperanto builds short words by combining roots and affixes (*re-*, *mal-*, *-ilo*, *-ejo*, *-ujo*), so a short native form usually exists. However, be careful with shortened English words such as "app" and "info", whose clipped forms are not established in Esperanto. For these two words, use the full Esperanto form (*aplikaĵo*, *informo/informoj*), regardless of the source.

| en-US source term | Esperanto word | Esperanto word usage |
|---|---|---|
| demo | prova versio, demonstraĵo | Use *prova versio* for a trial version of a product and *demonstraĵo* for a demonstration. Don't use *demo* as a noun. |
| gigabyte / GB | GB | After a number, use the symbol: "vi bezonos 2 GB por…". Spell out *gigabajto* only in running text without a number. |
| email account | retpoŝta konto | Short and transparent. Use *retpoŝto* for the service, *retmesaĝo* for one message, *retadreso* or *retpoŝta adreso* for the address. |
| PC | komputilo | Esperanto has no established abbreviation for "personal computer". Use *komputilo*; use *persona komputilo* only where the contrast with other devices matters. |
| app | aplikaĵo | Full form (first-listed in Komputeko under `application; app`). Although *apo* appears in informal use and under standalone `app` in Komputeko, prefer *aplikaĵo* in Rune unless the project glossary specifies otherwise. |
| info | informo, informoj | Full form. "More info" → *Pli da informo*. |

**Synonyms**

In Rune's en-US source voice, word variety can convey a more natural and conversational tone in especially longer text and informal topics.

Rune's voice in Esperanto can be conveyed through the use of synonyms too. For example, "to wish" is often translated as *deziri*, but in everyday speech people usually say *voli*. This translation may be used for a more natural and conversational tone and to deviate from what might be perceived as "formal".

In running text, prefer the everyday synonym in the right column to the term in the left column, except when quoting an already localized UI element.

| eo term | Preferred everyday synonym |
|---|---|
| deziri | voli |
| utiligi | uzi |
| efektivigi, plenumi | fari |
| aktivigi / malaktivigi (not as UI term) | ŝalti / malŝalti |
| instali denove | reinstali |
| komenci (not as UI term) | ekigi |
| nuligi (not as UI term) | rezigni (intransitive: *rezigni pri la ŝanĝoj*; *nuligi* takes a direct object: *nuligi la ŝanĝojn*) |
| forviŝi | forigi |

For usage of synonyms, always check the project glossary. In UI strings, keep the term the product already uses: Firefox, for example, uses *forigi* for "delete" everywhere, although *forviŝi* would also be correct. For the Cancel button, use the single term the product already uses (Firefox: *Nuligi*; LibreOffice: *Rezigni*) and never mix the two in one product.

### 2.1.3 Word-to-word translation

To achieve a fluent translation, word-to-word or literal translations should be avoided. If the concepts are translated without an overall understanding of the text, the content will not "sound" natural. This will result in customers not visiting the site again. A mere word-to-word translation will make the style stiff and unnatural. To make the text easily understood, split it into shorter sentences or units. You can omit unnecessary descriptions to make the text short and to the point.

In Esperanto, literal translation shows most often in three places: English word order copied into Esperanto, English compound nouns rendered as chains of *de* phrases, and English *-ing* forms rendered with participles where a noun in *-ado* or a plain verb is more natural.

Pay special attention to the length of the sentences. The pages should have a consistent look, and having a mixture of long and short text blocks in similar areas is visually unattractive (mixture of short/long titles, captions, paragraphs…). Prioritize the visual aspect, and as far as the meaning is conveyed, do not hesitate to omit words or use pronouns if the meaning is conveyed and this improves fluency.

Refer to the source text in the compiled pages in order to produce a natural sounding text. This will avoid having unnecessary repetitions and will help produce a more structured/cohesive text.

| English text | Correct Esperanto translation | Incorrect Esperanto translation |
|---|---|---|
| Rediscover your mouse and keyboard | Remalkovru vian muson kaj klavaron | Nova maniero uzi vian muson kaj vian klavaron |
| **Feel free to explore**<br>There's an app for everyone. Browse lists of top apps, view staff recommendations, and get personalized picks based on apps you already own. | **Esploru libere**<br>Estas aplikaĵo por ĉiu. Foliumu listojn de plej ŝatataj aplikaĵoj, legu rekomendojn de nia teamo kaj ricevu proponojn laŭ la aplikaĵoj, kiujn vi jam havas. | **Sentu vin libera esplori**<br>Ekzistas apo por ĉiuj. Foliumu listojn de supraj apoj, vidu personarajn rekomendojn kaj akiru personigitajn elektojn bazitajn sur apoj, kiujn vi jam posedas. |
| Connected to your people | Konektita al viaj karuloj | Konektita al via popolo |
| Trusted | Fidinda | Fidita |
| Windows reimagined and reinvented from a solid core of Windows 11 speed and reliability. It's an all-new touch interface. It's a new Windows for new devices. And it's your chance to be one of the first to try it out. | Windows, tute repensita kaj renovigita sur la solida bazo de la rapideco kaj fidindeco de Windows 11. Tute nova tuŝinterfaco. Nova Windows por novaj aparatoj. Kaj vi povas esti inter la unuaj, kiuj provas ĝin. | Ĝi estas Windows reimagita kaj reinventita el solida kerno de Windows 11-rapideco kaj fidindeco. Ĝi estas tute-nova tuŝa interfaco. Ĝi estas nova Windows por novaj aparatoj. Kaj ĝi estas via ŝanco esti unu el la unuaj provi ĝin. |
| When you use OneDrive, you'll never be without the documents, notes, photos, and videos that matter to you. Store anything on your OneDrive and it's automatically available from your trusted devices—no syncing or cables needed. | Kun OneDrive vi ĉiam havos la dokumentojn, notojn, fotojn kaj filmetojn, kiuj gravas por vi. Konservu ion ajn en OneDrive, kaj ĝi aŭtomate disponeblos en viaj fidindaj aparatoj, sen sinkronigo aŭ kabloj. | Kiam vi uzas OneDrive, vi neniam estos sen la dokumentoj, notoj, fotoj kaj videoj kiuj gravas al vi. Stoku ion ajn sur via OneDrive kaj ĝi estas aŭtomate havebla de viaj fiditaj aparatoj—neniu sinkronigado aŭ kabloj bezonataj. |
| **Simple sharing with anyone**<br>Share even large files and photos with your friends. All they need is a web browser—no worrying about attachment limits or what software they have. | **Dividu facile kun iu ajn**<br>Dividu eĉ grandajn dosierojn kaj fotojn kun viaj amikoj. Ili bezonas nur retumilon: ne plu zorgoj pri la grando de kunsendaĵoj aŭ pri ilia programaro. | **Simpla dividado kun iu ajn**<br>Dividu eĉ grandajn dosierojn kaj fotojn kun viaj amikoj. Ĉio kion ili bezonas estas retumilo—neniu zorgado pri kunsendaĵaj limoj aŭ kian programaron ili havas. |

### 2.1.4 Words and phrases to avoid

Rune's voice avoids an unnecessarily formal tone.

Similarly, in Esperanto, long, formal constructions should be avoided in favor of a simpler, more direct syntax. Heavy prepositional phrases are replaced by simple conjunctions; compound participle tenses are replaced by simple tenses (see 4.1.17 Verbs); and so on. The following table presents a short list of Esperanto example words or phrases to avoid and their equivalents in the modern voice.

> Note: some of the suggestions below might not fit all contexts. They are provided as examples.

| en-US source | Esperanto word to avoid | Esperanto word/phrase |
|---|---|---|
| (when) appropriate | (kiam) konvenas, (se) taŭgas | (kiam) eblas / (se) necesas |
| …and then… | kaj sekve de tio… | kaj poste… / kaj tiam… |
| about | koncerne, rilate al | pri |
| as long as… | kondiĉe ke… | se… |
| ask for | postuli (for "ask for"; *postuli* is right for "require", see 4.1.16), peti la disponigon de | peti |
| because | pro la fakto, ke | ĉar |
| detect | detekti (an error) | trovi (eraron) |
| follow these steps… | efektivigu la sekvajn paŝojn… | faru jene… / sekvu tiujn ĉi paŝojn… |
| however | malgraŭ tio, spite al tio | sed / tamen |
| if | en la okazo, ke | se |
| in addition,… | krom tio menciindas, ke… | ankaŭ… / krome… |
| in conjunction with | kune kun, kombine kun | kun |
| in order to | kun la celo de, cele al | por |
| please | bonvolu (in UI instructions) | (omit; use the *-u* form directly) |
| provide | provizi, liveri | doni |
| reinstall | instali denove | reinstali |
| request | postuli | peti |
| subsequent | subsekva | sekva / posta |
| to have the opportunity to | havi la eblecon | povi |
| try again | bonvolu reprovi | reprovu / provu denove |

## 2.2 Sample voice text

The source and target phrase samples in the following sections illustrate the intent of Rune's voice (adapted from Microsoft voice).

### 2.2.1 Address the user to take action

| en-US source | Esperanto | Explanation |
|---|---|---|
| The password isn't correct, so try again. Passwords are case-sensitive. | La pasvorto ne ĝustas. Reprovu. Pasvortoj distingas majusklojn kaj minusklojn. | The user has entered an incorrect password so provide the user with a short and friendly message with the action to try again. For a more natural translation, "please" (*bonvolu*) is omitted. |
| This product key didn't work. Check it and try again. | Tiu ĉi produktoŝlosilo ne funkciis. Kontrolu ĝin kaj reprovu. | The user has entered an incorrect product key. The message casually and politely asks the user to check it and try again. For a more natural translation, "please" is omitted. |
| All ready to go | Ĉio pretas | Casual and short message to inform user that setup has completed, ready to start using the system. |
| Would you like to continue? | Ĉu vi volas daŭrigi?<br>Ĉu daŭrigi? | Use of the second person pronoun *vi* to politely ask the user if they would like to continue. Conversational use is *voli*, not *deziri*. In short dialogs, the infinitive question *Ĉu daŭrigi?* is also natural. |
| Give your PC a name—any name you want. If you want to change the background color, turn high contrast off in PC settings. | Donu al via komputilo nomon, kian ajn vi volas. Se vi volas ŝanĝi la fonkoloron, malŝaltu la altan kontraston en la agordoj. | Address the user directly using the second person pronoun to take the necessary action. |

### 2.2.2 Explanatory text and providing support

| en-US source | Esperanto | Explanation |
|---|---|---|
| The updates are installed, but Windows 11 Setup needs to restart for them to work. After it restarts, we'll keep going from where we left off. | La ĝisdatigoj estas instalitaj, sed la instalilo de Windows 11 devas restarti, por ke ili funkciu. Post la restarto ni daŭrigos de tie, kie ni haltis. | The language is natural, the way people talk. In this case voice is reassuring, letting the user know that we're doing the work. Use of "we" (*ni*) provides a more personal feel. Note the volitive *funkciu* after *por ke* (see 4.1.16 Subjunctive). |
| If you restart now, you and any other people using this PC could lose unsaved work. | Se vi restartigos la komputilon nun, vi kaj aliaj homoj, kiuj uzas ĝin, povus perdi nekonservitan laboron.<br>OR<br>Se vi nun restartigos la komputilon, ĉiuj, kiuj uzas ĝin, povus perdi nekonservitan laboron. | Voice is clear and natural informing the user what will happen if this action is taken. Esperanto uses the future (*restartigos*) because the restart has not happened yet. |
| This document will be automatically moved to the right library and folder after you correct invalid or missing properties. | La dokumento aŭtomate moviĝos al la ĝusta biblioteko kaj dosierujo, kiam vi korektos la nevalidajn kaj aldonos la mankantajn atributojn. | Voice talks to the user informatively and directly on the action that will be taken. The intransitive *moviĝos* avoids an unnecessary passive. |
| Something bad happened! Unable to locate downloaded files to create your bootable USB flash drive. | Ho ve! Ne troviĝis la elŝutitaj dosieroj por krei vian startigeblan USB-memorilon. | Colloquial translation. Without complexity and using short sentences inform the user what has happened. |

### 2.2.3 Promoting a feature

| en-US source | Esperanto | Explanation |
|---|---|---|
| Picture password is a new way to help you protect your touchscreen PC. You choose the picture—and the gestures you use with it—to create a password that's uniquely yours. | Bildopasvorto estas nova maniero protekti vian komputilon kun tuŝekrano. Vi elektas la bildon kaj la gestojn, kiujn vi faras sur ĝi, kaj tiel kreas pasvorton nur vian. | Promoting Picture Password feature. Make the user the protagonist. The compound *bildopasvorto* is shorter and more natural than *pasvorto per bildo*. |
| Let apps give you personalized content based on your PC's location, name, account picture, and other domain info. | Permesu al aplikaĵoj personigi la enhavon laŭ la loko, nomo, kontobildo kaj aliaj domajnaj informoj de via komputilo.<br>Or<br>Lasu aplikaĵojn adapti la enhavon al vi laŭ la loko, nomo, kontobildo kaj aliaj domajnaj informoj de via komputilo. | Promoting the use of apps. Depending on the context of the string we can add some more familiarity to the text by using everyday words (*lasu*, *adapti al vi*). |

### 2.2.4 Providing how-to guidelines

| en-US source | Esperanto | Explanation |
|---|---|---|
| To go back and save your work, click Cancel and finish what you need to. | Por reiri kaj konservi vian laboron, elektu Nuligi kaj finu tion, kion vi bezonas fari. | Short and clear action using second person pronoun. |
| To confirm your current picture password, just watch the replay and trace the example gestures shown on your picture. | Por konfirmi vian nunan bildopasvorton, rigardu la reludon kaj ripetu la ekzemplajn gestojn sur via bildo. | Voice is simple and natural. The user isn't overloaded with information; we tell them only what they need to know to make a decision. Use clear, direct instructions with everyday language. |
| It's time to enter the product key. When you connect to the Internet, we'll activate Windows for you. | Nun tajpu la produktoŝlosilon. Kiam vi konektiĝos al la interreto, ni aktivigos Windows por vi.<br>Or<br>Estas tempo tajpi la produktoŝlosilon. Kiam vi konektiĝos al la interreto, ni aktivigos Windows por vi. | User is asked to provide product key. Use clear, direct and simple instructions. |

---

# 3 Inclusive language

Rune reaches listeners around the globe, so it's critical that all our communications are inclusive and diverse. These guidelines provide examples on how to use inclusive language and avoid habits that may unintentionally lead to marginalization, offense, misrepresentation, or the perpetuation of stereotypes.

**General guidelines**

**Comply with local language laws.** Esperanto has no legal status in any country, but text shipped in a given market must still meet that market's laws (for example consumer-protection wording or mandatory national-language text alongside Esperanto).

**Use plain language.** Use straightforward, concrete, and familiar words. Plain and accessible language will help people of all learning levels and abilities. Many Esperanto readers are learners; prefer common roots and regular derivations over rare roots, and several clear words over one long compound.

**Be mindful when you refer to various parts of the world.** If you name cities, countries, or regions in examples, make sure they're not politically disputed. In examples that refer to several regions, use equivalent references—for example, don't mix countries with states or continents. For country names, follow PIV and the Akademio's recommendations; where both *-io* and *-ujo* forms exist (*Francio / Francujo*), use one form consistently throughout a product.

**In text and images, represent diverse perspectives and circumstances.** Depict a variety of people from all walks of life participating fully in activities. Show people in a wide variety of professions, educational settings, locales, and economic settings. Because the Esperanto audience is worldwide, avoid examples tied to one country's holidays, currency or customs unless the content is for that country.

**Don't generalize or stereotype people by region, culture, age, or gender,** not even if the stereotype is positive. For example, when representing job roles, choose names that reflect a variety of gender identities and cultural backgrounds.

**Don't use profane or derogatory terms.** This includes old ethnic nicknames and derogatory derivations with *-aĉ-* applied to people or groups.

**Don't use slang that could be considered cultural appropriation.**

**Don't use terms that may carry unconscious racial bias or terms associated with military actions, politics, or controversial historical events and eras.**

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| primary/subordinate | master/slave | ĉefa/subordigita | mastro/sklavo |
| perimeter network | demilitarized zone (DMZ) | perimetra reto | senmilitigita zono |
| stop responding | hang | ĉesi respondi, ne respondas | pendi, frostiĝi |
| expert | guru | fakulo, spertulo | guruo |
| meeting | pow wow | kunveno | (a borrowed term for a ceremony of another culture) |
| colleagues; everyone; all | guys; ladies and gentlemen | kolegoj; ĉiuj; karaj ĉeestantoj | knaboj; sinjorinoj kaj sinjoroj |
| parent | mother or father | gepatroj; patro aŭ patrino | patroj (meant for both); patrino (as the default carer) |

## 3.1 Avoid gender bias

Use gender-neutral alternatives for common terms. Avoid the use of compounds containing gender-specific terms.

Esperanto has no grammatical gender, and most noun roots are neutral: *uzanto*, *programisto*, *aŭtoro*, *instruisto*, *kuracisto*, *persono*, *homo*, *infano*. The suffix *-ino* marks a female, and the prefix *ge-* means "of both sexes together" (*gepatroj*, *gefratoj*). A small group of roots, however, is male by default: *patro*, *frato*, *filo*, *viro*, *knabo*, *sinjoro*, *edzo*, *reĝo*, *onklo*, *nevo* and a few others. Gender bias in Esperanto therefore comes from three habits: using these male roots for everyone, adding *-ino* where sex is irrelevant, and using *li* for a person of unknown gender.

The table below contains examples of gender-biased words or compounds that should be avoided in Esperanto and the alternative that should be used to promote gender-inclusivity.

| Use this | Not this |
|---|---|
| personaro, laborantoj | viroj (meant for all staff) |
| instruistoj (neutral) | instruistoj kaj instruistinoj (where sex is irrelevant) |
| gepatroj | patroj (meant for parents) |
| gefratoj | fratoj (meant for siblings) |
| homaro | viraro (meant for humankind) |
| Estimata kliento / Saluton | Estimata sinjoro |

When presenting generalization, use neutral nouns and collective forms (for example, *uzantoj*, *personaro*, *gvidantaro*, *civitanoj*, *ĉiuj*). Don't add *-ino* to a neutral root unless the text is really about women, and don't build compounds from male roots (*viro-*, *-viro*) for jobs or roles: *fajrobrigadano*, not *fajroviro*.

Don't use gendered pronouns (*li*, *ŝi*) in generic references. Instead:

- Rewrite to use the second person (*vi*).
- Use the plural (*ili* is gender-neutral).
- Repeat the noun or use a neutral noun: *la persono*, *la uzanto*, *la aŭtoro*.
- Use *tiu*, *kiu* or *oni*: *Kiu kreis la dokumenton, tiu povas ŝanĝi ĝin.*
- Don't use *ĝi* for a person. Zamenhof allowed it for people of unknown sex, but readers today perceive it as dehumanizing.
- Don't use slashed forms (*li/ŝi*, *ŝli*) in product text.

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| Developers need access to servers in their development environments, but they don't need access to the servers in Azure. | A developer needs access to servers in his development environment, but he doesn't need access to the servers in Azure. | Programistoj bezonas aliron al la serviloj en siaj programmedioj, sed ne al la serviloj en Azure. | Programisto bezonas aliron al la serviloj en sia programmedio, sed li ne bezonas aliron al la serviloj en Azure. |
| When the author opens the document … | When the author opens her document … | Kiam la aŭtoro malfermas la dokumenton… | Kiam la aŭtorino malfermas sian dokumenton… |

**The pronoun *ri***

*Ri* is the most widespread proposal for a gender-neutral third-person singular pronoun. It is not official: in response #50 (*Kiam konvenas nek "li" nek "ŝi"*, published 24 June 2020), the Akademio's Lingva Konsultejo—stressing that it is purely advisory and non-decisive (*"instanco nure konsila, sed neniel decida"*)—stated regarding non-binary personal reference (without naming *ri* explicitly) that no expression had yet been accepted by the whole language community (*"ĝis nun ne aperis esprimo akceptita de la tuta lingvokomunumo"*). Its use has grown since about 2010, especially among younger speakers and on Esperanto Wikipedia, and PMEG has described it without discouraging it since 2019. Because many readers still don't know or don't accept it:

- Don't use *ri* for generic references in product UI or documentation unless the project glossary or the client asks for it. Rewrite instead, as shown above.
- Do use *ri* when writing about a real person who uses it.

When you're writing about a real person, use the pronouns that the person prefers, whether it's *li*, *ŝi*, *ri*, or another pronoun. It's OK to use gendered pronouns when you're writing about real people who use those pronouns themselves.

The masculine suffix *-iĉ-* and the singular *gepatro* are proposals or informal usage, not standard. Don't use them in product text.

> Note: Gender-neutral language should be used in new products and content going forward, but it's acceptable that we don't update all existing or legacy material.

## 3.2 Accessibility

Rune is built to empower everyone, including people with disabilities, to enjoy and manage their music effortlessly.

**Focus on people, not disabilities.** Don't use words that imply pity, such as *suferas de* or *viktimo de*. The preferred option is not to mention a disability unless it's relevant.

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| person with a disability | handicapped | persono kun handikapo | handikapulo, kriplulo |
| person without a disability | normal person; healthy person | persono sen handikapo | normala homo; sana homo |

**Use generic verbs that apply to all input methods and devices.** In procedures and instructions, avoid verbs that don't make sense with alternative input methods used for accessibility.

| Use this (English) | Not this (English) | Use this (Esperanto) | Not this (Esperanto) |
|---|---|---|---|
| Select | Click | Elekti | Alklaki; Frapeti |

Use *alklaki* only when the action really needs a mouse (for example, a right-click: *alklaku dekstre*), and *frapeti* only in content written for touch devices alone.

**Keep paragraphs short and sentence structure simple**—aim for one verb per sentence. Read text aloud and imagine it spoken by a screen reader.

**Spell out words like *pli*, *minus* and *proksimume*.** Screen readers can misread text that uses special characters like the plus sign (+), minus sign (-), greater than/smaller than (<>), and tilde (~).

**Use the real letters ĉ, ĝ, ĥ, ĵ, ŝ, ŭ.** Screen readers and Esperanto speech synthesizers read *cx* or *ch* letter by letter or as a different sound. Surrogate spellings make text inaccessible as well as harder to search.

---

# 4 Language-specific standards

This part of the style guide contains information and guidelines specific to Esperanto.

## 4.1 Grammar, syntax and orthographic standards

This section includes information on how to apply the general language and syntax rules to Rune's UI, online content, and documentation.

**The alphabet and substitute spellings**

The Esperanto alphabet has 28 letters: a b c ĉ d e f g ĝ h ĥ i j ĵ k l m n o p r s ŝ t u ŭ v z. The letters q, w, x and y are not part of it and appear only in unadapted foreign names and symbols (*Wi-Fi*, *Xbox*, *x-akso*).

- Always use the precomposed Unicode characters U+0108 (Ĉ), U+0109 (ĉ), U+011C (Ĝ), U+011D (ĝ), U+0124 (Ĥ), U+0125 (ĥ), U+0134 (Ĵ), U+0135 (ĵ), U+015C (Ŝ), U+015D (ŝ), U+016C (Ŭ) and U+016D (ŭ). Don't use combining circumflexes or breves, and never use look-alike characters from other scripts.
- The *Fundamento* allows the "h-system" (*ch, gh, hh, jh, sh*, and *u* for *ŭ*) when printers lack the letters. In *Oficialaj Informoj* no. 6 of 21 January 2007 (*Pri apartaj teknikaj bezonoj rilate al niaj alfabeto kaj ortografio*), the Akademio de Esperanto stated that only when circumstances do not permit the proper supersigned letters and special needs make the *Fundamento*'s h-system inconvenient may one use other characters or character combinations (*"aliaj signoj aŭ signokombinoj"*—which covers the x-system, *cx, gx, hx, jx, sx, ux*, though without naming it explicitly) strictly as a technical expedient causing no confusion and not aimed at orthographic reform. It is a tolerance for such cases, not an alternative spelling for normal text.
- In localized content, the real letters can always be used, so substitute systems are wrong in UI text, documentation, marketing and help. Use them only where the technology forces ASCII: file names, URLs, user names, e-mail addresses, code identifiers. In those places, prefer the x-system, because *cx* never occurs in a normal Esperanto word, while *ch* can (for example *flug·haveno*, *ses·hora*), and because x-system words sort correctly.
- Better still, in identifiers and URLs choose a word without supersigned letters where one exists.

| Context | Correct | Incorrect |
|---|---|---|
| UI text | Ŝanĝi la pasvorton | Sxangxi la pasvorton / Shanghi la pasvorton |
| URL slug | /eo/sxangxi-pasvorton or /eo/pasvorto | /eo/ŝanĝi-pasvorton (if the system can't handle Unicode URLs) |
| File name (ASCII only) | agordoj-cxefaj.txt | agordoj-chefaj.txt |

### 4.1.1 Abbreviations

**Common abbreviations**

You might need to abbreviate some words in the UI (mainly buttons or options names) due to lack of space. Esperanto abbreviations are formed in two ways, both described in PMEG:

- **By truncation, with a period:** the first letters of the word, ending in a consonant where possible (*ekz.* for *ekzemple*, *proks.* for *proksimume*).
- **By omission, with a hyphen:** the first and last letters, with a hyphen for the omitted part; the grammatical ending is kept (*s-ro* for *sinjoro*, *d-ro* for *doktoro*, *n-ro* for *numero*). The ending can be inflected: *s-roj*, *n-ron*.

Follow these rules:

- The order of the letters in the abbreviation should match that of the source word (*ĉap.* for *ĉapitro*).
- A word should not be abbreviated by omitting only one letter; a minimum of two characters should be omitted.
- Abbreviations formed by dropping the last letters should end in a consonant and take a period (*ekz.*, not *ekze.*, for *ekzemple*).
- Multi-word abbreviations can be written with or without periods (*k.t.p.* or *ktp*). Choose one form and use it consistently throughout a product. In UI strings, the forms without periods are preferred because they are shorter.
- In order to avoid confusing the reader, do not abbreviate a word in such a way that its abbreviation would coincide with an established convention for a different word (*min.* can mean *minuto* or *minimume*; spell one of them out).
- Don't abbreviate in sentences that a screen reader will read aloud if the full form fits.

> Note: Follow the normative references for this topic. PMEG describes the formation and pronunciation of abbreviations in its chapter on writing.

List of common abbreviations:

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

Don't treat words such as *metro* or *litro* as abbreviations. Unit and currency symbols (*m*, *l*, *km*, *h*, *kB*, *€*) are international symbols in Esperanto too, and they don't end in a period. Symbols are abbreviations used in the scientific and technical field and that are made up of letters or non-alphabetical characters. Symbols are used, for instance, to represent units of measurement or currency.

Example:

| Symbol | Full term |
|---|---|
| cm | centimetro |
| h | horo |
| kB | kilobajto |
| SE | sudoriento (international compass symbol, as in PIV) |

### 4.1.2 Acronyms

Acronyms are words made up of the initial letters of major parts of a compound term. Some well-known examples are WYSIWYG (What You See Is What You Get), DNS (Domain Name System) or HTML (Hypertext Markup Language).

In Esperanto, an acronym is not a word with an ending, so it cannot take the plural *-j* or the accusative *-n*. To inflect it, either let a preceding word carry the grammar or join the acronym to an Esperanto noun with a hyphen:

- *la USB-pordoj* (not *la USBj*), *tri PDF-dosierojn*, *Ŝaltu la VPN-on* (adding *-o* with a hyphen is accepted in informal text but avoid it in UI).
- Derivations take a hyphen: *UEA-ano*, *HTML-a*, *PDF-igi* (convert to PDF; prefer *konverti al PDF* in UI).
- Number agreement is shown by the noun or determiner: *du USB-memoriloj*.

Acronyms are read with Esperanto letter names (*bo*, *co*, *ĉo*, *do* and so on), or as a word if they are pronounceable (see 5.7.1).

**Localized acronyms**

Esperanto has few established acronyms of its own for technical terms (*TTT* for the World Wide Web is one; *UEA* and *TEJO* are organizations). When dealing with localized acronyms, if the acronym is widely used it should be used "as is" (without including the spelled out term). However, if the acronym appearing in the approved terminology database is not widely used or could be mistaken for another acronym, the recommendation is to spell out the term and include the acronym in parentheses the first time the acronym appears in the text. Don't invent Esperanto acronyms for English ones; if no Esperanto acronym is established, keep the English one (see below).

Example:

| en-US source | Esperanto |
|---|---|
| Uninterruptible power supply (UPS) management. | Administrado de la nerompebla elektroprovizo (UPS). |

**Unlocalized acronyms**

When an acronym will remain in English throughout a manual or other text, we need to consider the following:

- If the acronym is rather common, adding the fully spelled-out form will only confuse users. In these cases, the acronym can be used on its own. The following list contains examples of acronyms and/or abbreviations that are commonly understood. These should not be localized or spelled out in full in English:
  - ANSI (American National Standards Institute)
  - ISO (International Organization for Standardization)
  - IP
  - USB
  - URL
  - HDMI
  - PDF
  - VPN

If the acronym is not widely used, the first time it occurs, write its full name in Esperanto in normal font followed in parentheses by the English acronym. If there would be a need to spell the full name in English the first time the acronym appears in order to make it clear to the reader, spell the full name in Esperanto in normal font followed in parentheses by the acronym and its full spelling in English in italics.

Example:

| en-US source | Esperanto |
|---|---|
| This policy setting controls whether Excel can exchange data with other applications that use Dynamic Data Exchange (DDE). | Tiu ĉi agordo de politiko determinas, ĉu Excel povas interŝanĝi datumojn kun aliaj aplikaĵoj, kiuj uzas dinamikan interŝanĝon de datumoj (DDE).<br>OR<br>Tiu ĉi agordo de politiko determinas, ĉu Excel povas interŝanĝi datumojn kun aliaj aplikaĵoj, kiuj uzas dinamikan interŝanĝon de datumoj (DDE, *Dynamic Data Exchange*). |

### 4.1.3 Adjectives

In Esperanto, adjectives end in *-a* and agree with the noun they modify in number (*-j*) and case (*-n*): *nova dosiero*, *novaj dosieroj*, *Elektu la novajn dosierojn*. They are usually placed before the noun, but can follow it; in UI labels keep the order used elsewhere in the product. Please see PMEG for more information.

Agreement errors are frequent when a placeholder or a long phrase stands between adjective and noun. Check every string where an adjective refers to a noun in another part of the sentence, and predicative adjectives after *esti*, *ŝajni*, *iĝi* (*La dosieroj estas malfermitaj*).

Note that in Esperanto, unlike English, adjectives of nationality and language are not capitalized: *japana*, *ĉina*, *angla*.

| en-US source | Esperanto |
|---|---|
| Column "%1!s!" combines operations on Japanese characters with operations for Chinese characters. | La kolumno “%1!s!” kombinas operaciojn per japanaj signoj kun operacioj per ĉinaj signoj. |

**Adjective or *de* phrase**

English noun + noun compounds can become an adjective (*dosiera grando*), a compound word (*dosiergrando*) or a phrase with *de* (*grando de dosiero*). Use an adjective when it describes a kind or property, and *de* when it describes a real relation to a specific thing. The Mozilla Esperanto guide illustrates this with *kata nomo* (a name suitable for a cat) versus *nomo de kato* (the name of a cat).

| en-US source | Esperanto (preferred) | Esperanto (avoid) |
|---|---|---|
| File size | Grando de dosiero / Dosiergrando | Dosiera grando |
| Security devices | Sekurecaj aparatoj | Aparatoj de sekureco |

**Possessive adjectives**

The frequent use of possessives is a feature of the English language. Esperanto uses possessives more than Romance languages, but repeating *via* in every sentence still sounds heavy. Replace the possessive with the article *la*, or drop it, when the owner is obvious; keep it when using the article instead of the possessive would make the meaning too vague.

An exception to this rule is when the possessive adjective is part of a UI item, like for example:

*My network places* ⇒ *Miaj retaj lokoj*

| en-US source | Esperanto |
|---|---|
| Name your settings file | Nomu la agordodosieron |
| Type your phone number | Tajpu vian telefonnumeron |
| Pick a file on your computer | Elektu dosieron en la komputilo |

Alternatively, the original sentence containing "your" can be rephrased like in the following example:

| en-US source | Esperanto |
|---|---|
| Your audio hardware cannot play files like the current file. | Tiaj dosieroj ne estas ludeblaj per la nuna sonaparataro. |

**Reflexive *sia***

When the owner is the subject of the same clause, Esperanto uses the reflexive *sia* (*sian*, *siaj*), not *lia*, *ŝia*, *ĝia*, *ilia*. This is a frequent translation error from English *its/their*:

| en-US source | Esperanto (correct) | Esperanto (incorrect) |
|---|---|---|
| The app saves its settings automatically. | La aplikaĵo aŭtomate konservas siajn agordojn. | La aplikaĵo aŭtomate konservas ĝiajn agordojn. |
| Users can change their passwords. | Uzantoj povas ŝanĝi siajn pasvortojn. | Uzantoj povas ŝanĝi iliajn pasvortojn. |

### 4.1.4 Articles

Esperanto has only one article, the definite article *la*, which never changes form. There is no indefinite article: "a file" is simply *dosiero*. Follow the normative reference on this topic (PMEG, chapter on the article) and the Rune guidelines in this section.

- Don't translate "a/an" with *unu* unless the number matters.
- Use *la* for something already known or unique in context: *Alklaku la butonon Konservi.*
- Don't use *la* in UI commands, labels and titles, where English also has no article: *Malfermi dosieron*, *Nova dosierujo*.
- Don't use the elided form *l'* in product text.

| en-US source | Esperanto | Term Usage Note |
|---|---|---|
| query clause | kondiĉo de serĉomendo | When it refers to the clause of a specific query, use *la kondiĉo de la serĉomendo*; in general statements, use *kondiĉo de serĉomendo* without articles. |

**Unlocalized feature names**

Rune product names, third-party product names, and non-translated feature names are used without definite or indefinite articles in English. We treat them the same way in Esperanto products.

Example:

| en-US source | Esperanto |
|---|---|
| Microsoft 365 component | Komponanto de Microsoft 365 |
| Visual Studio Add-in | Aldonaĵo por Visual Studio |

**Localized feature names**

Translated feature names are handled in the following way:

- When the localized feature can be treated as a proper noun, then no article is used.
- When the localized feature name starts with a common noun (tool, wizard, etc.), then usually the article is included.

Example:

| en-US source | Esperanto |
|---|---|
| A page that can be easily edited in the web browser using Web Edit. | Paĝo, kiun vi povas facile redakti en la retumilo per Reta redaktado. |
| Create a new report project using Report Wizard | Kreu novan raportoprojekton per la Asistanto por raportoj. |

### 4.1.5 Capitalization

Esperanto capitalization differs from English capitalization. PMEG notes that Esperanto has no binding capitalization rules, so this guide sets the convention for our products. It follows the practice of PIV and the Mozilla Esperanto team: capitalize only the start of a sentence and proper names.

**General guidelines**

- For software interface elements, capitalize only the first letter of the first word in commands, dialog box titles, dialog box options, menus, buttons, and names of panes, views or windows. When running text refers to a UI element, keep the element's own capitalization; it works as a name in that context.

Example:

| en-US source | Esperanto |
|---|---|
| From the File menu, disable Save As Web Page Complete. | En la menuo Dosiero, malŝaltu la opcion Konservi kiel kompleta retpaĝo. |
| Open File | Malfermi dosieron (not *Malfermi Dosieron*) |

- Key names are written as on the localized key labels (see 5.6.4 Keys). Esperanto names for modifier keys are capitalized as names (*Stir*, *Maj*, *Alt*); keep the formatting of the letter in the combination as in the source.

Example:

| en-US source | Esperanto |
|---|---|
| Reply to group CTRL+G | Respondi al grupo Stir+G |
| Mark all as read Ctrl+Shift+A | Marki ĉion kiel legitan Stir+Maj+A |

- In headings, captions, table and figure titles, use initial capitals only for the first word and for proper nouns and interface terms that require it.

Example:

| en-US source | Esperanto |
|---|---|
| Quick Reference Guide | Rapida gvidilo |
| Working with Files | Labori kun dosieroj |

The following table shows the correct capitalization for different elements:

| Item | Initial capital? English | Initial capital? Esperanto | Example |
|---|---|---|---|
| Adjectives of nationality | Yes | No | argentina, brazila, nederlanda, rusa |
| Nouns of nationality and people | Yes | No | argentinano, brazilano, nederlandano, ruso |
| Names of days, months, seasons | Yes | No | lundo, januaro, printempo |
| Names of languages | Yes | No | la angla, la franca, la ĉina, la germana |
| The language name *Esperanto* | Yes | Yes (noun only) | Esperanto; but *esperanta*, *esperantisto*, *esperantlingva* |
| Names of countries, cities, organizations | Yes | Yes | Francio, Tokio, Universala Esperanto-Asocio |
| Titles before names | Yes | No | s-ro Zamenhof, d-ro Ludoviko Zamenhof |

> Note: Month names are lowercase in PIV, and this guide uses lowercase. Usage is divided: Zamenhof's texts and many publications capitalize them, PMEG (§35.5) explicitly recommends capitalizing month names (while prescribing lowercase for weekday names), and the CLDR locale data for `eo` capitalizes month names (*Januaro*). If dates are generated from CLDR, check the output against this guide and report any difference to engineering.

**Capitals with diacritics**

The supersigned letters have capital forms (Ĉ, Ĝ, Ĥ, Ĵ, Ŝ, Ŭ), and they must keep their diacritics when capitalized or in all-caps text: *ŜANĜI*, not *SHANGHI* or *SANGI*. Capital letters with diacritics are to be used unless their use is not possible due to software incompatibilities. For instance, names of functions in programming languages cannot take diacritics. Should the user type the name of the function with a diacritic, the software will return an error message, very general in nature and not indicative of the actual cause of the error.

### 4.1.6 Compounds

Esperanto builds new words freely by joining roots and affixes. Generally, compounds should be understandable and clear to the user. Overly long or complex compounds should be avoided. Keep in mind that unintuitive compounds are ultimately an intelligibility and usability issue.

Follow these rules, described in PMEG's chapter on word formation:

- The main element comes last: *retpoŝto* is a kind of *poŝto*, *dosierujo* a container (*-ujo*) for *dosieroj*, *fonbildo* a kind of *bildo*.
- Write compounds as one word. A hyphen or a linking vowel *-o-* may be added only where the word would otherwise be hard to read or pronounce (*uzantonomo* or *uzantnomo*; *dosiernomo*). PMEG notes that writing without a hyphen is preferred.
- Use a hyphen when one element is a foreign name, a number, an acronym or a symbol: *Microsoft-konto*, *Windows-agordoj*, *USB-memorilo*, *64-bita*, *3D-presilo*.
- Don't chain more than three roots in UI text. Split long compounds with *de*, *por* or an adjective: *agordoj de retpoŝta konto*, not *retpoŝtkontagordoj*.

For information on spelling of compound words in Esperanto, please refer to the normative references listed in 1.1 Reference material. Also, always follow the approved term for a given compound in the terminology database. If the approved term is inconsistent with similar approved terms, the inconsistency can be brought to the terminologist's attention by entering comments in the entry's feedback field. Below are a few examples of common software compound terms.

Example:

| en-US source | Esperanto |
|---|---|
| bi-directional | dudirekta |
| auto-correct | aŭtomata korektado |
| auto-joining | aŭtomata aliĝo |
| read-write | legebla kaj skribebla |
| sign in / sign out | ensaluti / elsaluti |
| upload / download | alŝuti / elŝuti |

When considering compounds in variables, user input or programming language elements, the first point to take into account is if the term is localizable or not. If it is not localizable, the term in the Esperanto text will remain unchanged. If the element is localizable, the following examples will provide an insight on how the terms should be rendered into Esperanto. Placeholders shown to readers (in syntax descriptions and help) may contain the real letters ĉ, ĝ, ĥ, ĵ, ŝ, ŭ; identifiers that users will type into code must stay ASCII, so choose words without supersigned letters or keep the English name.

Examples of generic conventions:

| en-US source | Esperanto | Description |
|---|---|---|
| Sub, If, ChDir, Print, True, Click, Debug | Sub, If, ChDir, Print, True, Click, Debug | These indicate language-specific keywords. They are not translated. |
| object, varname, arglist | objekto, variablonomo, argumentlisto | These usually indicate placeholders for information the user supplies. They will always start with lowercase. In Esperanto, a multi-word placeholder is normally a single compound word; if it must stay readable as several words, use lower camel case: *nomoDeVariablo*. |
| PathName, fileNumber | vojnomo, dosiernumero | These indicate placeholders for arguments where you can use either positional or named argument syntax. They will always start with lowercase. Prefer a compound; use lower camel case only if the compound is unclear. |
| [expressionlist] | [esprimolisto] | In syntax, items inside square brackets are optional. They will be translated. They will always start with lowercase. |
| MyString = "Hello, world!" | miaTeksto = "Hello, world!" | This is used for code, variables, and error message text. Identifiers must stay ASCII: *miaTeksto*, not *miaĈeno*. The string value is translated only if the sample's output is shown to the user. |
| MyVar = 312 | miaVariablo = 312 | |

### 4.1.7 Conjunctions

In Rune's en-US source voice, use of conjunctions is another way to help convey a conversational tone. Starting a sentence with a conjunction can be used to convey an informal tone and style.

The Esperanto modern voice can be conveyed through similar use of conjunctions. Starting a sentence with *Kaj*, *Sed* or *Do* is natural in spoken and informal written Esperanto. Avoid heavy connectors such as *Konsekvence*, *Krom tio necesas mencii, ke* or *Malgraŭ la fakto, ke* where a simple conjunction will do.

| en-US source text | Esperanto old use of conjunctions | Esperanto new use of conjunctions |
|---|---|---|
| That is to say, you can enter the web page path in the above text box or click Browse to look for it | Tio estas, vi povas entajpi la vojon de la retpaĝo en la supran tekstujon aŭ alklaki Foliumi por serĉi ĝin. | Do vi povas tajpi la adreson de la retpaĝo en la supra kampo aŭ elekti Foliumi por serĉi ĝin. |
| And finally, we need to find out a few things about the new IIS Virtual Server we will create... | Fine, estas necese, ke ni ekhavu kelkajn informojn pri la nova virtuala servilo de IIS, kiun ni kreos… | Kaj fine ni bezonas kelkajn informojn pri la nova virtuala servilo de IIS, kiun ni kreos… |
| And, in some cases, the Player can automatically use the codecs installed by other digital media playback and creation programs on your computer. | Krom tio, en kelkaj okazoj, la Ludilo kapablas aŭtomate utiligi la kodekojn, kiuj estis instalitaj de aliaj programoj… | Kaj foje la Ludilo povas aŭtomate uzi la kodekojn, kiujn aliaj programoj por ludi kaj krei aŭdvidaĵojn instalis en via komputilo. |

### 4.1.8 Gender

Esperanto has no grammatical gender: nouns have no gender class, and articles and adjectives don't change for gender. For the use of male and female words referring to people, see 3.1 Avoid gender bias.

The question the reference guides answer in this section, how to integrate an English loanword into the target language, arises in Esperanto too, but as a question of *ending and root* rather than of gender. When faced with an English loan word used in Rune or related software, consider the following options:

- **Motivation:** Can the concept be expressed by derivation from existing roots? (*cache* → *kaŝmemoro*, *browser* → *retumilo*). This is the preferred solution.
- **Analogy:** Is there an established Esperanto term for a similar concept whose pattern can be followed? (*bookmark* → *legosigno*, like *paĝosigno*).
- **Frequency:** Is the term used in other Esperanto software and documentation (Komputeko, Transvision, Vikipedio)? If so, which form is used most often?

If a loan root is unavoidable, give it an Esperanto spelling and the noun ending *-o* (*blogo*, *kodeko*), and check that it doesn't clash with an existing root. Keep unadapted English words only for proper names and terms that are deliberately left in English; mark them as foreign, for example in quotation marks, as the Mozilla Esperanto guide does (*Tipo de «ping»*; in Rune content, *Tipo de “ping”*, see 4.1.14).

Always consult the project glossary and Komputeko to confirm the use of a new loan word and its proper form to avoid inconsistencies.

Example:

| en-US source | Esperanto | Comment |
|---|---|---|
| Web | la reto, la TTT | Derived from *reto* (net); *TTT* (*tut-tera teksaĵo*) for the World Wide Web specifically. Don't use *veb*. |
| cache | kaŝmemoro | Compound of existing roots (*kaŝi* + *memoro*). |
| firewall | fajroŝirmilo | Compound of existing roots, calqued on the English image but transparent. |
| cookie | kuketo | Established term (used in Firefox). |
| tablet | tabulkomputilo | Compound (first-listed in Komputeko under `tablet PC`); *tabuleto* also appears in Komputeko and *tablojdo* in informal use, but *tabulkomputilo* is transparent. Avoid *tableto*, which means "small table". |

> Note: For information regarding gender neutrality in Rune, see 3.1 Avoid gender bias.

### 4.1.9 Localizing colloquialism, idioms, and metaphors

Rune's voice allows for the use of culture-centric colloquialisms, idioms and metaphors (collectively referred to as "colloquialisms").

Esperanto has its own idioms, many going back to Zamenhof's *Proverbaro Esperanta*, but they are less widely known than national-language idioms, and the international audience may not share the source culture. Choose from the following options to express the intent of the source text appropriately.

- Do not attempt to replace the source colloquialism with an Esperanto colloquialism that fits the same meaning of the particular context unless it is a perfect and natural fit for that context.
- Translate the intended meaning of the colloquialism in the source text (as opposed to literally translating the original colloquialism in the source text), but only if the colloquialism's meaning is an integral part of the text that can't be omitted.
- If the colloquialism can be omitted without affecting the meaning of the text, omit it.
- Don't use idioms that are calques from one national language (for example *tio estas peco de kuko* for "piece of cake"); most readers won't recognize them.

| en-US source | Esperanto |
|---|---|
| Thanks, you're all done and your PC is ready to go | Dankon! Ĉio estas farita, kaj via komputilo pretas por uzo. |
| It's a piece of cake. | Tio estas tre facila. |

### 4.1.10 Nonbreaking spaces

Use nonbreaking spaces (Ctrl+Shift+Spacebar in Word) between words that should not separate onto different lines. If two words are connected by a nonbreaking space, they will be kept together, even if subsequent editing causes line breaks to change. In Word, a non-breaking space looks like a degree symbol ( ° ), but it will print like a space.

Use nonbreaking spaces in the following instances:

- Between *ĉapitro*, *paĝo*, *aneksaĵo* (or their abbreviations) and the number or letter that follows.
- Between a number and its unit or currency symbol: *10 MB*, *25 °C*, *15 €*. The percent sign is the exception: no space (*50%*, see 4.1.11).
- As the thousands separator, where a space is used (see 4.1.11). CLDR uses the narrow nonbreaking space (U+202F) for `eo`.
- Between an abbreviated title and the name: *s-ro Zamenhof*, *d-ro Wennergren*.
- Between any items that should not be divided onto separate lines (For example, *Microsoft Office*, *Windows 11*).

> Note: Nonbreaking spaces sometimes cause problems in the generation of the final documents. In online help and live documentation content, use them only where the publishing system handles them; otherwise use a normal space. This doesn't apply to numbers formatted by the product, which keep the separator that CLDR supplies.

### 4.1.11 Numbers

This topic includes guidelines when to use numerals (symbol that represents a number, e.g. 1, 2, 3, 234, etc.) and when to spell out numbers (*unu*, *du*, *tri*, *ducent tridek kvar*) and other aspects for the particular language.

In Esperanto non-technical writing, numbers from one to ten, and round numbers that are one word (*dek*, *cent*, *mil*), are usually spelled out. Esperanto number words are written as separate words for tens and units (*dek ok*, *kvardek ses*), but tens and hundreds are single words (*kvardek*, *ducent*). For example:

| en-US | Esperanto |
|---|---|
| Now, some 18 years later... | Nun, ĉirkaŭ 18 jarojn poste… |
| I counted 4 records on the shelf. | Mi kalkulis kvar diskojn sur la breto. |

Use figures for numbers that require more words to spell out.

In technical/scientific and business writing, figures are preferred even when spelling would be brief.

Generally, figures are accepted for dates, addresses, percentages, fractions, decimals, scores, statistics and other numerical results, pages, identification numbers, and the time.

> Note: In software localization, usually the source usage is followed for simplicity and to avoid issues.

**Number format**

| Element | Esperanto convention | Example |
|---|---|---|
| Decimal separator | comma | 3,14 |
| Thousands separator | narrow nonbreaking space (U+202F); omit for four-digit numbers if the product allows | 10 000 000; 2500 |
| Percent | no space before % (CLDR pattern) | 50% |
| Currency | amount, space, symbol (CLDR pattern) | 10,50 € |
| Version numbers | keep the period | versio 4.2 |
| Ordinals | figure + *-a* (with hyphen) | 1-a, 2-a, 21-a |

PMEG recommends the decimal comma and advises against a period before decimals; for thousands it prefers narrow spaces. Don't use a period as thousands separator, because readers from many countries would read it as a decimal point.

**Plurals with numbers**

A noun after any number other than *unu* takes the plural *-j*, including zero and decimals: *0 dosieroj*, *1 dosiero*, *1,5 gigabajtoj*, *2 dosieroj*. The CLDR plural rules for `eo` have two categories (*one* for exactly 1, *other* for everything else). Make sure plural-sensitive strings use the product's plural mechanism instead of *dosiero(j)*.

**Dates and times**

| Element | Esperanto convention | Example |
|---|---|---|
| Full date | weekday, *la* + ordinal day + *de* + month + year | vendredo, la 11-a de decembro 2026 |
| Date as adverbial | accusative on the day | Ni renkontiĝos la 11-an de decembro. |
| Long date | day month year | 11 decembro 2026 |
| Short date | ISO 8601 (CLDR short format) | 2026-12-11 |
| Time | 24-hour clock, colon | 14:30; *je la 14:30* |
| Days of the week | lowercase | lundo, mardo, merkredo, ĵaŭdo, vendredo, sabato, dimanĉo |
| Months | lowercase | januaro, februaro, marto, aprilo, majo, junio, julio, aŭgusto, septembro, oktobro, novembro, decembro |

The CLDR abbreviations for weekdays are *di, lu, ma, me, ĵa, ve, sa* and for months *jan, feb, mar, apr, maj, jun, jul, aŭg, sep, okt, nov, dec* (CLDR currently capitalizes the month abbreviations; see the note in 4.1.5). The week starts on Monday unless the product follows the user's regional settings.

For more comprehensive rules on the appropriate use of numerals in Esperanto, consult PMEG's chapters on numbers and dates.

### 4.1.12 Prepositions

Be aware of proper preposition use in translations. Many translators, influenced by the English language, copy the English preposition instead of choosing the one Esperanto needs. The most frequent cases:

| English | Esperanto | Example |
|---|---|---|
| with (instrument) | per | Malfermi per Notepad |
| with (together with) | kun | Dividi kun amikoj |
| of (quantity) | da | multe da dosieroj, 2 GB da spaco |
| of (relation) | de | la nomo de la dosiero |
| about | pri | Pri Windows |
| for (purpose) | por | Ilo por bildoj |
| to (direction) | al | Sendi al telefono |
| until | ĝis | ĝis la 5-a de majo |
| (no exact equivalent) | je | je la 14:30; use *je* only when no other preposition fits |

Avoid the common mistake of coordinating two verbs, each of them followed by different prepositions, when they share a common complement. For example:

| en-US source | Esperanto |
|---|---|
| You can connect to or disconnect from the network at any time. | (Incorrect) Vi povas konektiĝi al aŭ malkonektiĝi de la reto iam ajn.<br><br>(Correct) Vi povas konektiĝi al la reto aŭ malkonektiĝi de ĝi iam ajn. |

The same applies to participles: write *mesaĝoj senditaj al X kaj ricevitaj de X*, not *mesaĝoj senditaj al kaj ricevitaj de X*, or rephrase.

**The accusative of direction**

After the place prepositions *en*, *sur*, *sub*, *antaŭ*, *malantaŭ*, *super*, the accusative *-n* shows movement *into* a place; without *-n*, the phrase shows where something is. This is a common source of errors in strings about moving, copying and saving:

| en-US source | Esperanto |
|---|---|
| Move the file to the Documents folder. | (Incorrect) Movu la dosieron en la dosierujo Dokumentoj.<br>(Correct) Movu la dosieron en la dosierujon Dokumentoj. / Movu la dosieron al la dosierujo Dokumentoj. |
| The file is in the Documents folder. | (Correct) La dosiero estas en la dosierujo Dokumentoj. |

When in doubt, *al* (which never takes the accusative) is always correct for direction.

For more information on this subject, see the normative references.

In Rune's voice, use of prepositions is another way to help convey a casual or conversational tone. Starting or ending a sentence with a preposition is acceptable practice in conveying this voice.

Ending a sentence with a preposition is not possible in Esperanto, but Rune's voice in Esperanto can be conveyed through the use of simple prepositions instead of the extended use of prepositional phrases (*pri* instead of *koncerne al*, *per* instead of *pere de*, *por* instead of *kun la celo de*).

| en-US source | Esperanto | Comment |
|---|---|---|
| This lookup can only be modified using the design view. | Vi povas modifi tiun ĉi serĉon nur en la desegna vido. | Avoid: *Tiu ĉi serĉo estas modifebla nur pere de la desegna vido.* |

### 4.1.13 Pronouns

The use of personal pronouns is a powerful way to express all the attributes of Rune's voice. The user is addressed directly through the use of first-person and second-person pronouns like "you." Third-person references, such as "user," are avoided as they sound formal and impersonal.

Rune's voice in Esperanto is conveyed similarly through the use of first-person and second-person pronouns, as shown in the examples below. In general, use first person (*mi*, *min*, *mia*) when the customer is telling the program or a wizard what to do: *Memori min*, *Mia konto*. Use second person (*vi*, *via*) when the program or a wizard is telling the customer what to do. Note that when the user is telling the program or a wizard what to do, the infinitive is used (*Konservi la pasvorton*).

| Esperanto classic user reference | Esperanto modern user reference |
|---|---|
| Uzantoj povas determini, kiam la novaj ĝisdatigoj estu instalataj. | Vi povas decidi, kiam instali novajn ĝisdatigojn. |
| Tiu ĉi agordo provizas la plej bonan vidaĵon por la uzantoj. | Elektu unu el tiuj ĉi kombinoj por vi. |

In Rune's Esperanto voice, the second person pronoun *vi* is used. Esperanto has no formal and informal "you": *vi* is used for one person and for many, for strangers and for friends, so warmth comes from word choice, not from the pronoun. The old singular pronoun *ci* exists in the *Fundamento* but is almost never used and sounds archaic or marked; don't use it.

Also keep in mind that *vi* is both singular and plural. Where the difference matters, add a word: *vi ĉiuj*, *ĉiu el vi*.

| en-US modern user reference | Esperanto |
|---|---|
| Many of you are, for sure, familiar with Microsoft webcast. | Certe multaj el vi jam konas la retelsendojn de Microsoft. |

Use *ni* when the product or company speaks (*Ni aktivigos Windows por vi*). Use *oni* for general statements without a specific agent (*Oni ne povas malfari tiun ĉi agon*), but prefer *vi* in instructions.

**Demonstratives**

Both *tiu ĉi* and *ĉi tiu* mean "this". Use one form consistently throughout a product. The Mozilla Esperanto guide prefers *tiu ĉi*; this guide follows it.

**Reflexive *si***

The reflexive pronoun *si* (*sin*, *sia*) refers back to the subject of the same clause (third person only). Check it in every string with a third-person subject: *La programo ĝisdatigas sin* (the program updates itself), not *ĝisdatigas ĝin* (which would mean it updates something else). See also 4.1.3 Adjectives.

| en-US source | Esperanto |
|---|---|
| You will help him solve his problems ... | Vi helpos lin solvi liajn problemojn… (his = the problems of another man)<br>Li solvos siajn problemojn… (his own) |

### 4.1.14 Punctuation

Punctuation marks (periods, commas, colons, question marks, and so on) in Esperanto are the same as in English. Esperanto has no inverted opening marks and no space before *?*, *!*, *:* or *;*. Follow PMEG regarding the use of punctuation.

**Bulleted lists**

Bulleted lists composed of full sentences will start with initial caps and end with a period.

> Example
>
> Kiam la instalado finiĝos:
>
> - Via komputilo havos nekunpremitan diskon.
> - La disko C estos kunpremita kaj havos pli da libera spaco.

In a bulleted list of elements that form part of the same sentence, the text in the bullets will start with lower case and use the appropriate punctuation (commas or semicolons, and an ending period).

> Example
>
> Tiuj konfliktoj okazas, kiam:
>
> - du versioj de la sama aplikaĵo devas funkcii samtempe,
> - la financa fako transiris al pli nova versio de la kontada programo aŭ
> - necesas aliri malnovan version de la programo por fermi la financan jaron.

Bulleted list items that are not full sentences, nor are they continuations of sentences will not have an ending period.

> Example
>
> Ĉefaj taskoj:
>
> - Kongrueco de aplikaĵoj
> - Virtualigo de la labortablo
> - Sekureco kaj regado

**Comma**

PMEG gives no binding comma rules, but standard practice, followed in this guide, is to put a comma before every subordinate clause introduced by *ke*, *kiu*, *kio*, *kie*, *kiam*, *ĉar*, *se*, *ĉu*, *por ke*, *kvankam*, and after a subordinate clause that comes first. Don't put a comma before *kaj* or *aŭ* joining two words or short phrases. Don't use a comma as a decimal sign and a thousands separator in the same product (see 4.1.11).

| Correct | Incorrect |
|---|---|
| Certiĝu, ke la kablo estas konektita. | Certiĝu ke la kablo estas konektita. |
| Se vi fermos la fenestron, la ŝanĝoj perdiĝos. | Se vi fermos la fenestron la ŝanĝoj perdiĝos. |

**Colon**

Use a colon to introduce a list, an explanation or a quotation. No space before the colon. The word after a colon starts with a lowercase letter unless it begins a full sentence or a list of full sentences, or is a proper name or UI label.

**Dashes and hyphens**

Three different dash characters are used in English:

***Hyphen*** (*dividostreko*)

The hyphen is used to divide words at the end of a line and to link parts of a compound word. In Esperanto, it is used:

- in compounds with foreign names, acronyms, numbers and symbols (*Microsoft-konto*, *USB-pordo*, *64-bita*);
- optionally, inside long compounds for readability (avoid in UI);
- in abbreviations formed by omission (*s-ro*, *n-ro*);
- in ordinal numbers written with figures (*la 3-a*, *la 3-an*);
- to divide words at the end of a line. PMEG gives no binding rule; prefer a break between word elements where possible (*ĉef-urbo*, not *ĉe-furbo*), otherwise between syllables.

Example:

| Esperanto | Comment |
|---|---|
| Tajpu dblspace post la sim-<br>bolo de la sistemo… | Hyphenation of *simbolo* |
| rilato inter kvalito kaj prezo / kvalito-prezo-rilato | Compound term; the phrase with *inter* is preferred. |

***En dash*** (*ĝis-streko*)

PMEG treats the range dash (*ĝis-streko*, –) and the minus sign (*minus-signo*, −, U+2212) as different characters. Use the real minus sign, not an en dash or a hyphen, for negative numbers (no space after it) and for subtraction (spaces around it).

Example:

| en-US source | Esperanto | Comment |
|---|---|---|
| − 18°C | −18 °C | No space between the minus sign and the number; space between the number and °C. |
| 3-2 | 3 − 2 | Spaces around the minus sign in subtraction. |

The en dash is also used in number ranges, such as those specifying page numbers. No spaces are used around the en dash in this case (PMEG).

Example:

| en-US source | Esperanto | Comment |
|---|---|---|
| pages 204–206 | paĝoj 204–206 | no spaces |

***Em dash*** (*haltostreko*)

English uses the em dash without spaces to emphasize an isolated element or introduce an element that is not essential to the meaning conveyed by the sentence. In Esperanto, PMEG describes the pause dash (*haltostreko*) with spaces around it. In product text, use an en dash with spaces ( – ) for this purpose, or, better, rephrase with a comma, a colon or parentheses. Don't copy an unspaced English em dash.

**Ellipses (Suspension points)**

Use the single ellipsis character (…, U+2026) where the product allows it. Keep in mind the following when using ellipses/suspension points:

- Make sure you remove all spaces before the ellipsis, even when this is used in source text.

Example:

| en-US source | Esperanto | Comment |
|---|---|---|
| Connecting, please wait … | Konektado… | no space before ellipsis |
| Loading... | Ŝargado… | Esperanto needs a subject or a noun; *Ŝargas…* without a subject is unidiomatic (see 4.1.15). |

- Sometimes command names appear in menus followed by ellipses to indicate that when pressing it, a dialog box will open. In current Microsoft English UI, the ellipsis marks a command that needs more input from the user before it runs; follow the source. The same convention applies in Esperanto in software; however, in references to that command (for instance in documentation or messages) the ellipses are not kept.

**Period**

For general usage information, please refer to the normative references. Do not use two spaces after a period, even if this occurs in the source text. Don't put a period after a symbol (*km*, *MB*), but do after abbreviations formed by truncation (*ekz.*); if a sentence ends with such an abbreviation, use only one period.

**Quotation marks**

In US source strings, you may find software references surrounded by English quotation marks.

PMEG accepts several kinds of quotation marks and does not prescribe one. The CLDR locale data for Esperanto uses curly double quotes (“ ”) with guillemets (« ») as the alternate form, and Firefox uses “ ”. In Rune Esperanto content, use curly double quotes (“ ”) in normal text and guillemets (« ») or single curly quotes (‘ ’) for a quotation inside a quotation. Use the terms *malfermaj citiloj* (opening quotation marks) or *fermaj citiloj* (closing quotation marks) when referring to an individual set of quotation marks.

Don't put spaces between the quotation marks and the quoted text (PMEG). Do not use quotation marks with user input unless the quotation marks are part of the input. In technical material, specify *simplaj* ( ' ) or *duoblaj* ( " ) quotation marks when the user must type them.

> Note: For the placement of other punctuation with quotation marks, follow the logic of the sentence: put the period inside the quotation marks only if it belongs to the quoted text.

When translating UI references in running text, follow the source text: if the source quotes the UI element, quote it in Esperanto too.

Example:

| en-US source | Esperanto |
|---|---|
| Try another ID, or tap "Show Available IDs" to see some suggestions. | Provu alian identigilon aŭ elektu “Montri disponeblajn identigilojn” por vidi kelkajn proponojn. |

**Parentheses**

In English, there is no space between the parentheses and the text inside them. Follow the same rule in Esperanto. Note that there is no space between the parentheses and the text inside them.

### 4.1.15 Sentence fragments

In Rune's voice, use of sentence fragments helps convey a conversational tone. They are used whenever possible as they are short and to the point.

Rune's voice in Esperanto can be conveyed through the use of sentence fragments in some cases. Esperanto handles fragments well with nouns (often in *-ado*) and with infinitives. Avoid a finite verb without a subject: English "Loading…" becomes *Ŝargado…*, not *Ŝargas…*. See the corresponding table below for some examples.

| en-US source text | Esperanto long form | Esperanto sentence fragment |
|---|---|---|
| Follow the steps below. | Sekvu la paŝojn sube. | Jen kiel fari / Faru jene (last example not a fragment) |
| Get more information | Ricevi pli da informoj | Pli da informo |
| Reading files… | La programo legas la dosierojn… | Legado de dosieroj… / Dosieroj legataj… |

### 4.1.16 Subjunctive

Esperanto has no subjunctive with separate tenses. Its place is taken by the volitive mood in *-u* (*volitivo*), which also serves as the imperative, and by the conditional in *-us*. The volitive is required in clauses that express a wish, purpose, command or necessity. Omitting it is one of the most frequent errors in translations from English.

- After *por ke* (so that), always use *-u*: *Restartigu, por ke la ŝanĝoj efiku.* (not *efikas*)
- After verbs and expressions of wanting, asking, ordering or necessity + *ke*: *Necesas, ke la dosiero estu fermita.* *Ni rekomendas, ke vi faru savkopion.*
- Use the conditional *-us* for unreal conditions, in both clauses: *Se vi konservus la dosieron, vi ne perdus la ŝanĝojn.*
- Don't use *-us* for real, possible conditions: *Se vi fermos la fenestron, la ŝanĝoj perdiĝos* (future, real), not *Se vi fermus…*.

| en-US source | Esperanto (correct) | Esperanto (incorrect) |
|---|---|---|
| Restart your PC so the changes take effect. | Restartigu la komputilon, por ke la ŝanĝoj efiku. | Restartigu la komputilon, por ke la ŝanĝoj efikas. |
| The administrator requires that you change your password. | La administranto postulas, ke vi ŝanĝu vian pasvorton. | La administranto postulas, ke vi ŝanĝas vian pasvorton. |

### 4.1.17 Verbs

In Rune's US English source voice, verb tense helps to convey clarity. Simple tenses are used. The easiest tense to understand is the simple present, like we use in this guide. Avoid future tense unless you are describing something that will really happen in the future and the simple present tense is inapplicable. Use simple past tense when you describe events that have already happened.

Rune's voice in Esperanto is conveyed similarly through the use of verb tense. Esperanto has three simple tenses (*-as*, *-is*, *-os*). Simple tenses are preferred over compound participle tenses (*estas instalinta*, *estis finita*, *estos fininta*), which sound heavy. Unlike English, Esperanto uses the future in time and condition clauses about the future: English "When you finish, the icon appears" is *Kiam vi finos…, la piktogramo aperos*, or with a general present for a habitual statement, *Kiam vi finas…, la piktogramo aperas*.

| en-US source text | Esperanto classic use of verb tense | Esperanto modern use of verb tense |
|---|---|---|
| After you finished installing the tool, the icon appears on the desktop. | Post kiam vi estos fininta la instaladon de la ilo, la piktogramo estos aperinta sur la labortablo. [*estos fininta*, *estos aperinta* are compound tenses] | Post kiam vi instalos la ilon, la piktogramo aperos sur la labortablo. [simple future in both clauses]<br><br>Post la instalado de la ilo la piktogramo aperas sur la labortablo. [general statement with a noun instead of a clause] |
| It is likely that either this computer or its partner computer was set to the incorrect time zone. | Estas probable, ke aŭ tiu ĉi komputilo aŭ ĝia partnera komputilo estis agordita al malĝusta horzono. [*estis agordita* is a compound tense] | Verŝajne tiu ĉi komputilo aŭ la partnera komputilo havas malĝustan horzonon. [simple present] |

**Verb forms in the UI**

Follow the convention used by the Mozilla Esperanto team, which matches common practice in Esperanto software:

- Use the volitive *-u* only when the program asks the user to do something: *Tajpu vian pasvorton*, *Elektu pli malgrandan valoron*.
- Use the infinitive *-i* for commands, buttons, menu items and options, which the user gives to the program: *Konservi*, *Malfermi dosieron*, *Nuligi*.
- Use a noun (in *-o* or *-ado*) for titles and status text: *Elŝutoj*, *Ŝargado…*. When both *-o* and *-ado* are possible, use the shorter form (*Importo* rather than *Importado*) if space is limited.

**Transitive and intransitive verbs**

Every Esperanto verb root is either transitive or intransitive, and English verbs that are both (*close*, *start*, *change*, *update*) need two different forms in Esperanto. Use *-igi* to make an intransitive verb transitive and *-iĝi* to make a transitive verb intransitive. Check every such verb against PIV.

| en-US source | Esperanto | Comment |
|---|---|---|
| The window closes. / Close the window. | La fenestro fermiĝas. / Fermu la fenestron. | *fermi* is transitive |
| The update starts. / Start the update. | La ĝisdatigo komenciĝas. / Komencu la ĝisdatigon. | *komenci* is transitive |
| The settings changed. | La agordoj ŝanĝiĝis. | *ŝanĝi* is transitive; *La agordoj ŝanĝis* is incorrect |
| The PC restarts. / Restart the PC. | La komputilo restartas. / Restartigu la komputilon. | *starti* is intransitive in PIV; use *restartigi* for the transitive meaning |

---

# 5 Localization considerations

Localization means that the translated text needs to be adapted to the local language, customs and standards. For Esperanto, "local" means the international Esperanto community: there is no single country, currency or set of holidays to adapt to, so adapt to the language and its conventions, and keep examples internationally neutral.

The language in Rune should have the "look and feel" of software originally written in Esperanto, using idiomatic syntax and terminology, while at the same time maintaining a high level of terminological consistency, so as to guarantee the maximum user experience and usability for our customers.

## 5.1 Accessibility

Accessibility options and programs are designed to make the computer usable by people with cognitive, hearing, physical, or visual disabilities.

Hardware and software components engage a flexible, customizable user interface, alternative input and output methods, and greater exposure of screen elements. Some accessible products and services may not be available in Esperanto; for example, few screen readers and speech synthesizers include an Esperanto voice. Please double-check with the appropriate resources, and don't promise in Esperanto text a feature (such as voice input or read-aloud) that does not support Esperanto.

General accessibility information can be found at https://www.microsoft.com/en-us/accessibility/.

## 5.2 Applications, products, and features

Application/product names are often trademarked or may be trademarked in the future and are therefore rarely translated. Occasionally, feature names are trademarked, too (e.g. IntelliSense™). Before translating any application, product, or feature name, please verify that it is in fact translatable and not protected in any way.

When a product name contains a preposition, it is recommended to translate the preposition, unless there are specific trademark/copyright instructions preventing the translation. Make sure to consult the project glossary.

| en-US source | Esperanto |
|---|---|
| Microsoft Defender for Office 365 | Microsoft Defender por Office 365 |

Product names keep their original spelling, including letters outside the Esperanto alphabet (*Xbox*, *Word*). They don't take Esperanto endings; inflect them through a noun: *la Windows-agordoj*, *en via Xbox-konzolo*.

**Feature names**

Wizard names in Esperanto should follow the approved format: *Asistanto por* + noun (*Asistanto por raportoj*) or *Asistanto por* + infinitive + object (*Asistanto por krei kontojn*). Use the term for "wizard" set in the project glossary consistently.

**Version numbers**

Version numbers always contain a period, even though Esperanto uses the decimal comma:

| en-US source | Esperanto |
|---|---|
| Version 4.2 | Versio 4.2 |

Version numbers are usually also a part of version strings, but technically they are not the same.

**Translation of version strings**

Product, feature and component names are often located in the so-called "version strings" as they appear in the software.

Version strings that contain copyright information should always be translated.

Example:

| en-US source | Esperanto |
|---|---|
| © 2026 Microsoft Corporation. All rights reserved. | © 2026 Microsoft Corporation. Ĉiuj rajtoj rezervitaj. (Check the project glossary for the approved forms of "All rights reserved" and "Microsoft Corporation".) |

## 5.3 Copilot predefined prompts

Copilot prompts are the instructions or questions you use to tell Copilot what you want it to do. You can ask Copilot to create or edit content, ask questions, summarize information, and catch up on things.

Across various Microsoft products, you will find an array of predefined prompts designed to guide users in creating, learning, and using Microsoft Copilot.

**Best practices for the localization of Copilot predefined prompts**

Copilot prompts are functional. It is crucial that the translations for Copilot predefined prompts are accurate, consistent, concise, natural, and use the appropriate tone of voice. Please remember that the quality of these translations can significantly influence Copilot responses or outcomes. Before localizing prompts into Esperanto, confirm that the model behind the feature handles Esperanto input; if it doesn't, the prompts should not be offered in Esperanto.

- **Be clear and specific:** English prompts are generally questions or requests starting with an action verb. Make sure the target prompts are natural questions or requests. In Esperanto, use the volitive *-u* for requests (*Listigu…*, *Resumu…*) and *Kio*, *Kiuj*, *Kiel* or *Ĉu* for questions. Avoid using vague language. Use clear and specific phrases or keywords.
- **Keep it conversational:** Be consistent with Rune's voice principles. Use simple and natural language when translating prompts. Avoid adopting a tone that resembles a machine. Use *vi* and everyday words.
- **Be polite and professional:** Use kind and respectful language, as this helps foster collaboration and improves the AI's responsiveness and performance. Don't use slang and jargon. *Bonvolu* is not needed; the *-u* form is already polite in Esperanto.
- **Use quotation marks:** This helps Copilot know what to write, modify, or replace for the user.
- **Pay attention to punctuation, grammar, and capitalization:** Clear communication helps collaboration between Copilot and the user. Check the accusative and the agreement of adjectives with care, because a missing *-n* can change who does what.
- **Pay attention to the placement of entity tokens:** An entity token is a placeholder that is used to trigger a pop-up menu in the UI to let customers choose an entity, such as a file, contact, meeting, so that the prompt uses specific data from the specified entity. As with any other placeholder, an entity token is not localizable, and the position of the entity token should make sense in the target text syntax. Because the entity token cannot take the accusative ending, put it after a preposition or a noun that carries the grammar: *Proponu novan enkondukon por la dosiero <entity>*.
- **Entity token localization exception:** Some prompts may be a display text (i.e., an example) and, in such cases, the entity token needs to be translated. Read the Dev comment carefully.

  Exception example:

  Source string: List key points from [file]
  DevComment=Translate [file]

- **Be consistent:** Some English prompts are remarkably similar. Make sure to translate them consistently.

| Source prompt | Target prompt |
|---|---|
| List ideas for a fun remote team building event | Listigu ideojn por amuza teamfortiga aranĝo por kolegoj, kiuj laboras defore |
| What are the goals and topics from the meeting? Format each section with a bolded heading, a bulleted list, and bolded names | Kiuj estas la celoj kaj temoj de la kunveno? Formatu ĉiun sekcion per grasigita titolo, bula listo kaj grasigitaj nomoj. |
| Propose a new introduction to `<entity type='file'>file</entity>` | Proponu novan enkondukon por la dosiero `<entity type='file'>file</entity>` |
| What were the open issues from `<entity type='meeting'>meeting</entity>`? | Kiuj demandoj restis malfermitaj post la kunveno `<entity type='meeting'>meeting</entity>`? |
| Give me ideas for icebreaker activities for a new team | Donu al mi ideojn por interkonaj ludoj por nova teamo |
| Create a list of `<placeholder>color names inspired by the ocean</placeholder>` | Kreu liston de `<placeholder>nomoj de koloroj inspiritaj de la oceano</placeholder>` |

## 5.4 Frequent errors and conflictive terms

The following table provides a short list of terms that should be avoided in Esperanto. This is not intended to be a complete list. Most entries are needless loans from English, which other Esperanto software has already replaced with established words.

| Not to be used | Recommended translation | Reason/Explanation |
|---|---|---|
| selekti | elekti | *Elekti* is a Fundamental root and covers "select". |
| printi, printilo | presi, presilo | Established terms. |
| kliki, kliko | alklaki, klako | *Alklaki* is established in software (and is transitive: *alklaku la butonon*). In instructions, prefer *elekti*; keep *alklaki* for mouse-specific actions (see 3.2). |
| fajlo | dosiero | Established term. |
| foldero | dosierujo | Established term. |
| brovsero, retesplorilo | retumilo | Established term; Firefox replaced *retesplorilo* with *retumilo*. |
| paĝosigno, bukmarko | legosigno | Established term in Firefox. |
| daŭnlodi, ŝuti malsupren | elŝuti | Established term. |
| aplo, apo | aplikaĵo | See 2.1.2 Word choice. |
| implicita (for "default") | norma (default value, default browser); in technical text *defaŭlta* or *apriora*, as the project glossary sets | *Implicita* means "implicit" and is easily misread. Komputeko lists *defaŭlta* first (including for LibreOffice) and *norma* for Firefox/GNOME; *apriora* also appears in LibreOffice/community usage. |
| eventuala (for "eventual") | fina, posta | False friend: *eventuala* means "possible, which may happen". |
| kontroli (for "control") | regi, stiri | False friend: *kontroli* means "check, verify". |
| aktuala (for "actual") | vera, reala | False friend: *aktuala* means "current, topical". |
| sinjoro (generic) | — (rephrase) | See 3.1 Avoid gender bias. |
| ĝi (for a person) | li, ŝi, tiu, la persono | See 3.1 Avoid gender bias. |
| Ŝargas… | Ŝargado… | A finite verb needs a subject (see 4.1.15). |

The following subsections include a list of words and word pairs that frequently pose problems in localization.

**a) Check and verify (*kontroli*, *konfirmi*, *certiĝi*, *certigi*)**

The distinction between *kontroli*, *konfirmi*, *certiĝi* and *certigi* should be maintained.

*Kontroli* should be used:

- To check whether something is correct, present or working
- To examine something according to rules

*Konfirmi* should be used with the meaning of:

- Declare or show that something is true or accepted (confirm an action, a password, an email address)

*Certiĝi* should be used with the meaning of:

- Make sure of something yourself, find out for certain (*Certiĝu, ke…*, as in Firefox)

*Certigi* should be used with the meaning of:

- Ensure a result, or assure someone of something (*La programo certigas, ke…*)

The term *kontroli* will be used as the translation for "to check" and "to verify" in the sense of testing; *konfirmi* for "to confirm".

| en-US source | Esperanto |
|---|---|
| Please, check that the network cable is… | (+) Kontrolu, ĉu la retkablo estas… |
| CHKDSK is verifying free space (stage %1 of %2)… | (−) CHKDSK konfirmas la liberan spacon (etapo %1 el %2)…<br>(+) CHKDSK kontrolas la liberan spacon (etapo %1 el %2)… |
| Tells cmd.exe whether to verify that your files are written correctly to a disk. | (−) Indikas al cmd.exe, ĉu certigi, ke la dosieroj estas ĝuste skribitaj al disko.<br>(+) Indikas al cmd.exe, ĉu kontroli la ĝustan skribon de la dosieroj al disko. |

**b) Ignore**

Translating "ignore" always as *ignori* is a bulk translation to avoid. *Ignori* means "deliberately take no notice of"; in many UI contexts, the action is really *preterlasi* (skip), *ne atenti* (disregard) or *ne konsideri* (leave out of account). The choice of one or another has to be determined on a case by case basis, to see which one fits best.

| en-US source | Esperanto | Comment |
|---|---|---|
| Ignore this error throughout the document | (−) Ignori tiun ĉi eraron en la tuta dokumento | In this example a better translation would be *Preterlasi tiun ĉi eraron en la tuta dokumento*. |
| Ignore words in uppercase (in a spellchecker) | (−) Ignori vortojn majusklajn | Better: *Ne kontroli vortojn en majuskloj*. |
| Found a private Information Store mailbox for server %1. The DS/IS consistency check will be ignored. | (+) La kontrolo de kohereco DS/IS estos preterlasita. | *Preterlasi* is a suitable translation for this example. |
| The mapping of the URL %1 to the queue %2 was ignored. This URL is already mapped to another queue | (+) La ligo de la URL %1 al la vico %2 ne estis konsiderita. Tiu ĉi URL jam estas ligita al alia vico. | |

**c) Occurrence**

The standard translation would be *apero* (one appearance of something in a text) or *okazo* (one time something happens), not *okazaĵo* (an event).

Examples:

(−) Nombro de okazaĵoj
(+) Nombro de aperoj

**d) Transitive and intransitive forms**

Using a transitive verb without an object, or an intransitive verb with one, is the most frequent grammatical error in Esperanto software. See 4.1.17 Verbs.

| (−) | (+) |
|---|---|
| La programo ĝisdatiĝas la datumojn. | La programo ĝisdatigas la datumojn. |
| La elŝuto komencis. | La elŝuto komenciĝis. |
| La komputilo restartigos. | La komputilo restartos. |

## 5.5 Trademarks

Trademarked names (including Rune and third-party trademarks such as Microsoft) shouldn't be localized unless local laws require translation and an approved translated form of the trademark is available. A list of Microsoft trademarks is available for your reference at the following location: https://www.microsoft.com/en-us/legal/intellectualproperty/Trademarks/

Don't add Esperanto endings to trademarks (*Windows-o*, *Excelo*); see 5.2.

## 5.6 Software considerations

This section refers to all menus, menu items, commands, buttons, check boxes, etc., which should be consistently translated in the localized product.

### 5.6.1 Arrow keys

The arrow keys move input focus among the controls within a group. Pressing the right arrow key moves input focus to the next control in tab order, whereas pressing the left arrow moves input focus to the previous control. Home, End, Up, and Down also have their expected behavior within a group. Users can't navigate out of a control group using arrow keys.

For the equivalent arrow key names in Esperanto, see 5.6.4 Keys.

### 5.6.2 Error messages

Error messages are messages sent by the system or a program, informing the user of an error that must be corrected in order for the program to keep running. The messages can prompt the user to take action or inform the user of an error that requires rebooting the computer.

Considering the underlying principles of Rune's voice, translators are encouraged to apply them to ensure target translation is more natural, empathetic and not robot-like.

| en-US source | Esperanto |
|---|---|
| Oops, that can't be blank... | Ups, tio ne povas resti malplena… |
| Not enough memory to process this command. | Ne estas sufiĉe da memoro por prilabori tiun ĉi komandon. |

**Esperanto style in error messages**

It is important to use consistent terminology and language style in the localized error messages, and not just translate them as they appear in the US product.

**Syntax and punctuation**

Syntax and punctuation in error messages may not necessarily be consistent in English. An error message is usually made of two distinct elements: the part that mentions the problem, and the sentence describing the steps to resolve it or indicating the consequences of the error. The English text can separate those two elements either with a period, a semicolon, or a colon. Because of the need to reach a concise and homogeneous style, use the period as a separator. The result is that each element is clearly defined and is more visible.

Short nominal phrases may replace full sentences when space is very limited, but in Esperanto full short sentences are usually just as short and read more naturally.

| en-US source | Esperanto |
|---|---|
| The disk is full. You cannot save this file. | La disko estas plena. Ne eblas konservi la dosieron. |

Quite often error messages in English take exclamation marks. There is no need to transfer those exclamation marks to the Esperanto translation.

| en-US source | Esperanto |
|---|---|
| Operation failed! | La operacio malsukcesis. |

The impersonal form is preferred over the excessive repetition of *vi*. Esperanto offers several impersonal forms: *ne eblas* + infinitive, *oni*, intransitive verbs in *-iĝi*, and the passive. Name the cause of a problem as the subject when it is known. Only if the context alone is clear enough, the reference to the user will be removed.

| en-US source | Esperanto |
|---|---|
| You installed a hardware device, and your computer stopped working | La komputilo ĉesis funkcii pro la instalita aparato. |
| You have not selected a modem. Press OK to go back and make a selection that matches your modem. | Neniu modemo estas elektita. Elektu Akcepti por reiri kaj elekti la ĝustan modemon. |

**The verb *esti***

Very often you can omit the verb "to be" in very short messages. Use the nominal form only in short labels; in sentences, keep *esti*, because a missing verb can make an Esperanto adjective ambiguous.

| en-US source | Esperanto |
|---|---|
| The specified device is invalid. | La indikita aparato ne validas. |
| This command is not available. | Komando ne disponebla. (label) / Tiu ĉi komando ne disponeblas. (sentence) |

However, in long sentences when there are lots of participles, the verbal structure will be preferred.

| en-US source | Esperanto |
|---|---|
| An error number was specified that is not defined in the system. | La indikita erarnumero ne estas difinita en la sistemo. |

Note that Esperanto can turn an adjective root into a verb (*validi*, *disponebli*, *mankas*), which gives short, natural messages: *La pasvorto ne validas*, *Mankas la dosiero*.

**Standard phrases in error messages**

The phrases below commonly occur in error messages. When you are translating them, try to use the provided target phrases. However, feel free to use other ways to express the source meaning if they work better in the context.

Examples:

| English | Translation | Example | Comment |
|---|---|---|---|
| Cannot …<br>Could not …<br>Unable to... | Ne eblas…*<br>Ne eblis… | Ne eblas malfermi la dosieron. | Messages that start with one of these forms usually convey, in a generic way, the impossibility of carrying out a task. These forms should all be translated as *Ne eblas* + infinitive. The focus should be on the action, rather than the subject.<br><br>*Note: For messages containing "could not", if it is important to convey the idea that the action occurred in the past, *Ne eblis* should be used (Firefox: *Ne eblis krei kodon QR*). |
| Failed to …<br>Failure of … | Malsukcesis…<br>Eraro dum… | La konekto malsukcesis.<br>Eraro dum la kriptografia operacio. | Translate messages that finish with *failed* or start with *Failure* or *Failed to* as *[subject] malsukcesis* or *Eraro dum* + noun.<br><br>Note: When the verb form *failed to* appears in the middle of the sentence, with a subject and a complement, follow this construction: subject + *ne povis* + infinitive, as in:<br>Setup failed to initialize.<br>*La instalilo ne povis ekfunkcii.* |
| … occurred<br>… has occurred | <omission><br>okazis eraro | Skriberaro.<br>Eraro dum la rekonekto de %2 al %3. | It is advisable to omit the translation for *occurred* or *has occurred* in error messages like "A write fault occurred" or "An error occurred while reconnecting %2 to %3" whenever possible. Where a full sentence is needed, use *Okazis eraro*. |
| Not enough memory<br>Insufficient memory<br>There is not enough memory<br>There is not enough memory available | Ne sufiĉas memoro…<br>Ne estas sufiĉe da memoro… | Ne estas sufiĉe da memoro por fini la operacion.<br>Ne estas sufiĉe da spaco en la disko por instali la elektitajn programojn. | Even though there are several valid ways to convey this idea, it is always preferable to be concise and consistent when translating error messages. Note *da* after *sufiĉe* (see 4.1.12). |
| ... is not available<br>... is unavailable | … ne disponeblas | La komando ne disponeblas. | In the source text, it is very common to omit the verb (is/are) in error messages. In Esperanto, keep the verb *disponebli* in sentences; omit only in short labels. |
| ... not found | … ne troviĝis / Ne troviĝis… | Ne troviĝis la dosiero…<br>Ne troviĝis la valoro en la agorda registro. | Use this form when encountering messages like *File not found* or *Value not found in Configuration Registry*. Avoid *ne trovita* without a verb in sentences. |

**Error messages containing placeholders**

When localizing error messages containing placeholders, try to find out what will replace the placeholder. This is necessary for the sentence to be grammatically correct when the placeholder is replaced with a word or phrase. Note that the letters used in placeholders convey a specific meaning, see examples below:

- `%d`, `%ld`, `%u`, and `%lu` means <number>
- `%c` means <letter>
- `%s` means <string>

Examples of error messages containing placeholders:

- "Checking Web %1!d! of %2!d!" means "Checking Web <number> of <number>".
- "INI file "%1!-.200s!" section" means "INI file "<string>" section".

Take the meaning of the placeholder into account when translating strings; treat it as a usual noun, numeral etc. and move it into the relevant position to comply with the rules of the language.

In Esperanto, a placeholder cannot carry the accusative *-n* or the plural *-j*. Place it where it needs no ending: after a preposition or a noun (*la dosiero %s*, *en %s*), or as the subject. Avoid structures where the placeholder must be a direct object.

| en-US source | Esperanto (correct) | Esperanto (avoid) |
|---|---|---|
| Can't open %s. | Ne eblas malfermi la dosieron %s. | Ne eblas malfermi %s. (if %s is a noun that needs *-n*) |
| %d files selected | Elektitaj dosieroj: %d / %d dosieroj elektitaj (with plural handling) | %d dosiero(j) elektita(j) |

### 5.6.3 Keyboard shortcuts

Sometimes, there are underlined or highlighted letters in menu options, commands or dialog boxes. These letters refer to keyboard shortcuts (access keys), which help the user to perform tasks more quickly. For example, the following menu options:

- <u>N</u>ova
- <u>K</u>onservi
- <u>O</u>pcioj

The following table lists special options for keyboard shortcuts in US-English interfaces and describes whether each option is allowed in Esperanto:

| Keyboard shortcuts special options | Usage: Is it allowed? | Notes |
|---|---|---|
| "Slim characters", such as I, l, t, r, f can be used as keyboard shortcuts | yes | Only when no other character is available. |
| Characters with downstrokes, such as g, j, p can be used as keyboard shortcuts | yes | Only when no other character is available. |
| Extended characters can be used as keyboard shortcuts | no | Don't use ĉ, ĝ, ĥ, ĵ, ŝ, ŭ: most Esperanto users type on keyboards without these keys. |
| An additional letter, appearing between brackets after item name, can be used as a keyboard shortcut | yes | Only when no letter of the item name is available; this is Mozilla Esperanto practice (*Malfermi dosieron (F)*). |
| A number, appearing between brackets after item name, can be used as a keyboard shortcut | no | |
| A punctuation sign, appearing between brackets after item name, can be used as a keyboard shortcut | no | |
| Duplicate keyboard shortcuts are allowed when no other character is available | n/a | This is an engineering decision. |
| No keyboard shortcut is assigned when no more characters are available (minor options only) | n/a | This is an engineering decision. |

Content writers usually just refer to "keyboard shortcuts" in content for a general audience. In localization, however, we distinguish the following terms:

| Term | Usage |
|---|---|
| access key (*alirklavo*) | A subtype of keyboard shortcut. A letter or number that the user types to access UI controls that have text labels. Access keys are assigned to top-level controls so that the user can use the keyboard to move through the UI quickly.<br>Example: F in Alt+F<br>Example in UI localization: H&ome<br>In keyboard shortcuts, most access keys are used with the Alt key. |
| key tip | The letter or number that appears in the ribbon when the Alt key is pressed.<br>In UI localization, the key tip is the last character present in the strings after the "\`" character.<br>Example: In UI localization Home\`H |
| shortcut key (*ordonklavo*, *fulmoklavo*) | A subtype of keyboard shortcut. A key that the user types to perform a common action without having to go through the UI. Shortcut keys are not available for every command.<br>Example: Ctrl+N, Ctrl+V<br>In keyboard shortcuts, most shortcut keys are used with the Ctrl key.<br>Ctrl+letter combinations and function keys (F1 through F12) are usually the best choices for shortcut keys. |

Additional notes:

- When choosing keyboard shortcuts, it is important to choose the most significant letters, generally the first character, for the most important commands in a specific context, e.g. *Dosiero*, *Nova*, and using the remaining letters for the remaining items. If possible, use characters as close to the beginning of a word as possible. Ideally, there should be no items in the same dialog using the same keyboard shortcut, but if not enough letters are available, localizers will have to resort to duplicates.
- Keyboard shortcuts consistency should be kept throughout a product and within a product family. Office and Windows should be used as reference.
- Access keys are localized: don't forget to change them when you translate the label, or the letter may not appear in the Esperanto text at all.

### 5.6.4 Keys

In English, references to key names, like arrow keys, function keys and numeric keys, appear in normal text (not in small caps). The same formatting is applicable for Esperanto.

There is no Esperanto keyboard layout with localized key caps; users have keyboards labeled in English or in their own national language. The names below are the forms used on screen by Esperanto localizations (Firefox platform strings, and GTK keyboard labels where Firefox has none). In running text, write *la klavo X* or a compound such as *la stirklavo*. In documentation, add the key cap label in parentheses on first mention if users may not recognize the Esperanto name: *la stirklavo (Ctrl)*.

| en-US key name | Esperanto key name |
|---|---|
| Alt | Alt |
| Backspace | Retropaŝo |
| Break | Haltiga klavo (Komputeko / Bertilo Wennergren; or *Haltiga klavo (Break)* for keycap clarity) |
| Caps Lock | Majuskla baskulo (GTK: *Majuskla baskulo estas ŝaltita*) |
| Ctrl | Stir |
| Delete | Viŝ (short label) / Foriga klavo |
| Down Arrow | Malsupren |
| End | Fino |
| Enter | Enig |
| Esc | Esk |
| Home | Komenco |
| Insert | Enm (short label) / Enmeta klavo |
| Left Arrow | Maldekstren |
| Num Lock | Nombra baskulo |
| Page Down | Paĝo malsupren |
| Page Up | Paĝo supren |
| Pause | Paŭzo |
| Right Arrow | Dekstren |
| Scroll Lock | Ruluma baskulo |
| Shift | Maj |
| Spacebar | Spacoklavo |
| Tab | Tabklavo |
| Up Arrow | Supren |

| en-US key name | Esperanto key name |
|---|---|
| Windows key | Win, Windows-klavo |
| print screen | Presi-klavo (GTK label) |
| menu key | Menuoklavo |

> Note: *Stir*, *Maj*, *Enig*, *Esk*, *Viŝ*, *Enm*, *Retropaŝo*, *Tabklavo*, *Komenco*, *Fino*, *Paĝo supren/malsupren* and the arrow names are the forms Firefox uses in Esperanto. GTK uses longer forms (*Stirklavo*, *Majuskliga klavo*, *Eniga klavo*, *Paĝo_suben*). Choose one set per product and record it in the glossary. In key combinations, use the short forms (*Alt+Spaco*, *Alt+Tab*), as in 5.6.6.

### 5.6.5 Numeric keypad

It is recommended that you avoid distinguishing numeric keypad keys from the other keys, unless it is required by a given application. If it is not obvious which keys need to be pressed, provide necessary explanations (*la klavo 5 de la nombra klavareto*).

### 5.6.6 Shortcut keys

Shortcut keys are keystrokes or combinations of keystrokes used to perform defined functions in a software application. Shortcut keys replace menu commands and are sometimes given next to the command they represent. While access keys can be used only when available on the screen, shortcut keys can be used even when they are not accessible on the screen.

Unlike Spanish, Esperanto localizations don't change the letter of a shortcut key: there is no Esperanto keyboard and no national convention, so the letters stay as in the English product (Mozilla Esperanto practice). Only the modifier names are localized, in the form the platform displays them.

**Standard shortcut keys**

| en-US command | en-US shortcut key | Esperanto command | Esperanto shortcut key |
|---|---|---|---|
| **General Windows shortcut keys** | | | |
| Help window | F1 | Helpo | F1 |
| Context-sensitive Help | Shift+F1 | Kunteksta helpo | Maj+F1 |
| Display pop-up menu | Shift+F10 | Montri la kuntekstan menuon | Maj+F10 |
| Cancel | Esc | Nuligi | Esk |
| Activate/Deactivate menu bar mode | F10 | Ŝalti/malŝalti la menubreton | F10 |
| Switch to the next primary application | Alt+Tab | Iri al la sekva aplikaĵo | Alt+Tab |
| Display next window | Alt+Esc | Montri la sekvan fenestron | Alt+Esk |
| Display pop-up menu for the window | Alt+Spacebar | Montri la menuon de la fenestro | Alt+Spaco |
| Display pop-up menu for the active child window | Alt+- | Montri la menuon de la aktiva subfenestro | Alt+- |
| Display property sheet for current selection | Alt+Enter | Montri la atributojn de la elektitaĵo | Alt+Enig |
| Close active application window | Alt+F4 | Fermi la aktivan fenestron | Alt+F4 |
| Switch to next window within (modeless-compliant) application | Alt+F6 | Iri al la sekva fenestro de la aplikaĵo | Alt+F6 |
| Capture active window image to the Clipboard | Alt+Prnt Scrn | Kopii bildon de la aktiva fenestro al la tondujo | Alt+Presi-klavo |
| Capture desktop image to the Clipboard | Prnt Scrn | Kopii bildon de la labortablo al la tondujo | Presi-klavo |
| Access Start button in taskbar | Ctrl+Esc | Malfermi la menuon Starto | Stir+Esk |
| Display next child window | Ctrl+F6 | Montri la sekvan subfenestron | Stir+F6 |
| Display next tabbed pane | Ctrl+Tab | Montri la sekvan langeton | Stir+Tab |
| Launch Task Manager and system initialization | Ctrl+Shift+Esc | Lanĉi la Taskoadministrilon | Stir+Maj+Esk |
| **File menu** | | | |
| File New | Ctrl+N | Dosiero Nova | Stir+N |
| File Open | Ctrl+O | Dosiero Malfermi | Stir+O |
| File Close | Ctrl+F4 | Dosiero Fermi | Stir+F4 |
| File Save | Ctrl+S | Dosiero Konservi | Stir+S |
| File Save as | F12 | Dosiero Konservi kiel | F12 |
| File Print Preview | Ctrl+F2 | Dosiero Antaŭrigardo de presado | Stir+F2 |
| File Print | Ctrl+P | Dosiero Presi | Stir+P |
| File Exit | Alt+F4 | Dosiero Eliri | Alt+F4 |
| **Edit menu** | | | |
| Edit Undo | Ctrl+Z | Redakti Malfari | Stir+Z |
| Edit Repeat | Ctrl+Y | Redakti Refari | Stir+Y |
| Edit Cut | Ctrl+X | Redakti Eltondi | Stir+X |
| Edit Copy | Ctrl+C | Redakti Kopii | Stir+C |
| Edit Paste | Ctrl+V | Redakti Alglui | Stir+V |
| Edit Delete | Ctrl+Backspace | Redakti Forigi | Stir+Retropaŝo |
| Edit Select All | Ctrl+A | Redakti Elekti ĉion | Stir+A |
| Edit Find | Ctrl+F | Redakti Serĉi | Stir+F |
| Edit Replace | Ctrl+H | Redakti Anstataŭigi | Stir+H |
| Edit Go To | Ctrl+G | Redakti Iri al | Stir+G |
| **Help menu** | | | |
| Help | F1 | Helpo | F1 |
| **Font format** | | | |
| Italic | Ctrl+I | Kursiva | Stir+I |
| Bold | Ctrl+B | Grasa | Stir+B |
| Underlined/Word underline | Ctrl+U | Substrekita | Stir+U |
| All caps | Ctrl+Shift+A | Ĉiuj majuskloj | Stir+Maj+A |
| Small caps | Ctrl+Shift+K | Etaj majuskloj | Stir+Maj+K |
| **Paragraph format** | | | |
| Centered | Ctrl+E | Centrigi | Stir+E |
| Left aligned | Ctrl+L | Ĝisrandigi maldekstren | Stir+L |
| Right aligned | Ctrl+R | Ĝisrandigi dekstren | Stir+R |
| Justified | Ctrl+J | Ĝisrandigi ambaŭflanke | Stir+J |

> Note: The command names in this table (*Malfari*, *Refari*, *Eltondi*, *Kopii*, *Alglui*, *Elekti ĉion*) follow Firefox's Esperanto strings; *Grasa*, *Kursiva*, *Substrekita* and *Ĝisrandigi maldekstren/dekstren* follow LibreOffice. Where a product shows the modifier keys as *Ctrl* and *Shift* because the operating system draws the shortcut labels, keep what the system shows.

## 5.7 Voice video considerations

A good product or tutorial video addresses only one intent (one customer problem), is not too long, has high audio quality, has visuals that add to the information, and uses the right language variant/dialect/accent in voiceover.

For Esperanto, "the right accent" means clear standard pronunciation: the five pure vowels, every letter pronounced, stress on the second-to-last syllable, and *r* rolled or tapped. Avoid strong features of any one national accent.

**Successful techniques for voicing video content**

- **Focus on the intent.** Show the best way to achieve the most common task and stick to it.
- **Show empathy.** Understand and acknowledge the viewer's situation.
- **Use SEO (Search Engine Optimization).** Include search phrases in the title, description, and headers so that people can easily find the topic. Include both the Esperanto term and, where users are likely to search for it, the English product name.
- **Talk to the customer as if they are next to you,** watching you explain the content.
- **Record a scratch audio file.** Check for length, pace and clarity.

### 5.7.1 Pronunciation of English terms and acronyms

Generally speaking, English terms and product names left unlocalized in target material should be pronounced the English way. For instance, Microsoft must be pronounced the English way. However, if Esperanto has an established pronunciation for some common term, the local pronunciation should be used. Moreover, pronunciation can be adapted to the Esperanto phonetic system if the original pronunciation sounds very awkward in Esperanto.

- Generally speaking, English terms and product names should be pronounced in English with a slight Esperanto accent.
- If numbers are involved, pronounce them in Esperanto, e.g.: Windows 11 is pronounced "Windows dek unu" /ˈwindoʊs dek ˈunu/.
- Esperanto stress always falls on the second-to-last syllable; don't move English product names to Esperanto stress, but do stress Esperanto words correctly (*komPUtilo*, *aplikAĴo*).
- "r" is pronounced the Esperanto way (rolled or tapped).

| Example | Phonetics | Comment |
|---|---|---|
| SecurID | [sɪˈkjʊər aɪ diː] | English pronunciation. |
| .NET | [dot net] | Do not pronounce *punkto net*; this is a proper name. |
| Snipping Tool | [ˈsnɪpɪŋ tuːl] | English pronunciation. No epenthetic vowel is needed: Esperanto allows *sn-* at the start of a word (*snobo*). |

**Acronyms and abbreviations**

Acronyms are pronounced like real words, adapted to the local pronunciation:

| Example | Local pronunciation | Comment |
|---|---|---|
| RADIUS | [ˈradius] | |
| RAM | [ram] | |
| ISO | [ˈiso] | Do not pronounce it "aiso". |
| LAN | [lan] | |
| WAN | [wan] | |
| PIN | [pin] | |
| UEA | [u e a] | Esperanto acronym of three vowels, read as letters. |
| TEJO | [ˈtejo] | Esperanto acronym read as a word. |

Other abbreviations are pronounced letter by letter, with the Esperanto letter names (consonant + *o*: *bo, co, ĉo, do, fo, go* and so on; vowels as themselves; *ŭo* for ŭ). The foreign letters are named *kuo* (q), *duobla vo* or *vavo* (w), *ikso* (x) and *ipsilono* (y) (PMEG; *vavo* is also in PIV).

| Example | Local pronunciation |
|---|---|
| ICMP | i-co-mo-po |
| IP | i-po |
| TCP/IP | to-co-po i-po |
| XML | ikso-mo-lo |
| HTML | ho-to-mo-lo |
| URL | u-ro-lo |
| USB | u-so-bo |
| PDF | po-do-fo |

> Note: Many Esperanto speakers say well-known computing acronyms the English way (*pi-di-ef*). In product videos, use the Esperanto letter names unless the term is a product name.

**URLs**

"http://" should be left out; the rest of the URL should be read entirely.

"www" should be left out if the site works without it; if it must be read, say *vavo vavo vavo* /ˈvavo ˈvavo ˈvavo/. Don't say *ŭo*, which is the name of the Esperanto letter ŭ.

The "dot" should be omitted, but can also be read out. If read out, then it must be pronounced the Esperanto way, as *punkto*.

| Example | Local phonological transcription | Comment |
|---|---|---|
| http://www.microsoft.com | /ˈmajkrosoft ˈpunkto kom/ | "http://" and "www" are left out. |

**Punctuation marks**

Most punctuation marks are naturally implied by the sound of voice, e.g. ? ! : ; ,

En dashes (–) are used to emphasize an isolated element. They should be pronounced as a comma, i.e. as a short pause.

**Special characters**

Pronounce special characters such as / \ < > + - using the Esperanto names in the project glossary. Common forms: */* *oblikvo*, *\\* *retroklino*, *-* *streketo*, *_* *substreko*, *@* *ĉe*, *+* *plus*, *<* *malpli granda ol*, *>* *pli granda ol*.

### 5.7.2 Tone

Use a tone matching the target audience, e.g. a more informal, playful and inspiring tone may be used for Rune and similar consumer apps, or formal, informative, and factual in technical texts etc.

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
- Fine to alternate between first and second person (for the second person, use *vi*)
- Repetition of big points is fine

**Visuals**

- Eye is guided through the procedure
  - Smooth, easily trackable pointer motions
  - Judicious callout use
- Appropriate use of motion graphics and/or branding-approved visuals

**Ending**

- Recaps are unnecessary

---

> **Sources consulted for this adaptation**
>
> - Microsoft Localization Style Guides for Spanish (Spain), French (France), Italian (Italy) and English (United Kingdom): structure and generic content.
> - Mozilla localization community, *Style Guide Esperanto (eo)*, mozilla-l10n/styleguides (verb forms in UI, capitalization, access keys, untranslated command keys, choice of *tiu ĉi*, reference works).
> - Firefox Esperanto strings (mozilla-l10n/firefox-l10n, `eo`): key names, button labels, sample terminology (*Akcepti*, *Nuligi*, *Agordoj*, *Elŝutoj*, *legosigno*, *kuketo*, *norma*, *Ne eblis…*).
> - GTK Esperanto translation (`po/eo.po`): keyboard labels.
> - LibreOffice Esperanto translation: button labels (*Akcepti*, *Rezigni*); formatting commands (*Grasa*, *Kursiva*, *Substrekita*, *Ĝisrandigi maldekstren/dekstren*); *apriora*.
> - Unicode CLDR `eo` locale data: number symbols and patterns, date and time formats, quotation marks, list patterns.
> - Komputeko (`en.komputeko.net`, database updated 2021-05-28) & ESPDIC: verified entries for *sinkronigo*, *defaŭlta*/*norma*, *majuskla baskulo*, *kaŝmemoro*, *fajroŝirmilo*, *kuketo*, *tabulkomputilo*, *retumilo*, *legosigno*, *elŝuti*, *aplikaĵo*/*apo*, and *haltiga klavo* (`Break` key).
> - PMEG (v15.5, §35.5 *Majuskloj kaj minuskloj ĉe propraj nomoj*, and writing/punctuation chapters): decimal comma, thousands spacing, capitalization (month names capitalized, weekdays lowercase), quotation marks, dashes, abbreviations, letter names, end-of-line division.
> - Akademio de Esperanto (verified at primary sources): *Oficialaj Informoj* no. 6 of 21 January 2007 (*Pri apartaj teknikaj bezonoj rilate al niaj alfabeto kaj ortografio*) on substitute spellings; Lingva Konsultejo response #50 (*Kiam konvenas nek "li" nek "ŝi"*, 24 June 2020) on non-binary personal pronouns.
> - vortaro.net announcement of 8 November 2026: PIV 2026+ is the official PIV; PIV 2020 at 2020.vortaro.net.
> - Minecraft Java Edition language list: Esperanto as `eo_uy`.
