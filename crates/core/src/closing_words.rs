//! The words by which `closing.rs` tells an item that closes the window or
//! ends its program, in 23 languages.
//!
//! One line for each language, in this order: English, German, French,
//! Spanish, Italian, Portuguese, Dutch, Catalan, Polish, Swedish, Danish,
//! Norwegian, Finnish, Czech, Slovenian, Hungarian, Turkish, Russian,
//! Ukrainian, Serbian, Japanese, Chinese, Korean. A word stands in the first
//! language that has it, and a language without a word of its own has no line.

/// To close something. It is the window when nothing else is named ("Close
/// All"), whenever the window or the program is ("Close Window"), and when
/// it is a tab: the last one takes the window with it.
#[rustfmt::skip]
pub(super) const CLOSE: &[&str] = &[
    "close",
    "schließen", "schliessen",
    "fermer",
    "cerrar",
    "chiudi", "chiudere",
    "fechar",
    "sluiten", "sluit",
    "tanca",
    "zamknij",
    "stäng",
    "luk",
    "lukk",
    "sulje",
    "zavřít",
    "zapri",
    "bezárás", "bezárása",
    "kapat",
    "закрыть",
    "закрити",
    "затвори", "zatvori",
    "閉じる",
    "关闭", "關閉",
    "닫기",
];

/// To leave something. It is the program, whatever it is called ("Exit
/// Notes", "Save-Exit"), unless all that is named is something [`INSIDE`].
#[rustfmt::skip]
pub(super) const LEAVE: &[&str] = &[
    "exit", "quit",
    "quitter",
    "salir",
    "esci",
    "sair",
    "afsluiten",
    "surt", "ix",
    "wyjdź", "wyjście",
    "izhod",
    "kilépés",
    // Also as the capitals "ÇIKIŞ" and "ÇIK" become in lower case.
    "çıkış", "çık", "çikiş", "çik",
    "выход", "выйти",
    "вихід", "вийти",
    "изађи", "izađi",
    "退出", "離開", "离开",
];

/// To end something, which can be a recording or a call. It is the program
/// when nothing else is named, or the program, or that it is saved first.
#[rustfmt::skip]
pub(super) const END: &[&str] = &[
    "beenden", "verlassen",
    "terminar", "finalizar",
    "encerrar",
    "beëindigen", "verlaten",
    "zakończ", "koniec", "opuść",
    "avsluta",
    "afslut",
    "avslutt",
    "lopeta", "poistu",
    "ukončit", "konec", "opustit",
    "končaj", "zapusti",
    "завершить", "завершение", "покинуть",
    "завершити", "покинути",
    "заврши", "крај", "напусти", "završi", "kraj", "napusti",
    "終了", "終了する",
    "結束", "结束",
    "종료", "끝내기", "나가기",
];

/// Whole names that say it in other words, or in one that can mean
/// something else when more stands beside it.
#[rustfmt::skip]
pub(super) const NAMES: &[&str] = &[
    "delete frame", "delete this frame", "end program", "end application", "terminate program",
    "terminate application", "restart to update",
    "ende",
    "uscita",
    "излаз", "izlaz",
];

/// A window, and a program.
#[rustfmt::skip]
pub(super) const WINDOW: &[&str] = &[
    "window", "windows", "frame", "program", "programs", "application", "applications", "app",
    "fenster", "programm", "programme", "anwendung", "anwendungen",
    "fenêtre", "fenêtres", "programmes", "logiciel",
    "ventana", "ventanas", "programa", "programas", "aplicación", "aplicaciones",
    "finestra", "finestre", "programma", "programmi", "applicazione", "applicazioni",
    "janela", "janelas", "aplicação", "aplicações", "aplicativo", "aplicativos",
    "venster", "vensters", "toepassing", "toepassingen",
    "finestres", "aplicació", "aplicacions",
    "okno", "okna", "programu", "aplikację", "aplikacji", "aplikacje",
    "fönster", "fönstret", "fönstren", "programmet", "programmen", "appen",
    "vindue", "vinduet", "vinduer", "vinduerne", "programmer", "programmerne",
    "vindu", "vinduene",
    "ikkuna", "ikkunan", "ikkunat", "ohjelma", "ohjelmasta", "sovellus", "sovelluksesta",
    "aplikaci", "aplikace",
    "aplikacijo",
    "ablak", "ablakok", "alkalmazás", "alkalmazásból", "programból",
    "pencere", "pencereyi", "pencereler", "pencereleri", "uygulama", "uygulamayı", "uygulamadan",
    "programı", "programdan",
    "окно", "окна", "программу", "программы", "приложение", "приложения", "работу", "работы",
    "вікно", "вікна", "програму", "програми", "застосунок", "роботу",
    "прозор", "прозоре", "програм", "апликацију", "prozor", "prozore", "aplikaciju",
    "ウィンドウ", "ウインドウ", "アプリケーション", "アプリ", "プログラム",
    "窗口", "視窗", "程序", "程式", "应用程序", "應用程式", "应用", "應用",
    "창", "윈도우", "프로그램", "앱",
];

/// A tab of a window.
#[rustfmt::skip]
pub(super) const TAB: &[&str] = &[
    "tab", "tabs",
    "registerkarte", "registerkarten", "reiter",
    "onglet", "onglets",
    "pestaña", "pestañas",
    "scheda", "schede",
    "aba", "abas", "guia", "guias", "separador", "separadores",
    "tabblad", "tabbladen",
    "pestanya", "pestanyes",
    "kartę", "karty", "zakładkę", "zakładki",
    "flik", "fliken", "flikar", "flikarna",
    "fane", "fanen", "faner", "fanerne", "faneblad", "faneblade",
    "fanene",
    "välilehti", "välilehdet",
    "kartu", "záložku", "záložky",
    "zavihek", "zavihke",
    "lap", "lapok", "fül", "fülek",
    "sekme", "sekmeyi", "sekmeleri",
    "вкладку", "вкладки",
    "картицу", "картице", "језичак", "језичке", "karticu", "kartice",
    "タブ",
    "标签页", "标签", "选项卡", "分頁", "索引標籤", "頁籤",
    "탭",
];

#[rustfmt::skip]
pub(super) const ALL: &[&str] = &[
    "all", "everything",
    "alle", "alles",
    "tout", "tous", "toute", "toutes",
    "todo", "todos", "toda", "todas",
    "tutto", "tutti", "tutta", "tutte",
    "tudo",
    "tot", "tots", "totes", "ho",
    "wszystko", "wszystkie",
    "alla", "allt",
    "alt",
    "kaikki",
    "vše", "všechno", "všechny", "všechna",
    "vse", "vsa",
    "összes", "minden", "mind",
    "tüm", "tümünü", "hepsini", "bütün",
    "все", "всё",
    "всі", "усі", "усе",
    "све", "sve",
    "すべて", "全て", "全部",
    "所有",
    "모두", "모든", "전체",
];

#[rustfmt::skip]
pub(super) const SAVE: &[&str] = &[
    "save",
    "speichern", "sichern",
    "enregistrer", "sauvegarder",
    "guardar",
    "salva",
    "salvar", "gravar",
    "opslaan", "bewaren",
    "desa",
    "zapisz",
    "spara",
    "gem",
    "lagre",
    "tallenna",
    "uložit",
    "shrani",
    "mentés",
    "kaydet",
    "сохранить",
    "зберегти", "записати",
    "сачувај", "sačuvaj",
    "保存", "儲存",
    "저장",
];

/// What can stand beside the verb and names nothing else to close: that it
/// is not saved first, that the program goes on in the tray, and that it is
/// not asked.
#[rustfmt::skip]
pub(super) const BESIDE: &[&str] = &[
    "without", "saving", "discard", "changes", "tray", "force",
    "ohne", "zu", "änderungen", "verwerfen",
    "sans", "modifications",
    "sin", "cambios",
    "senza", "salvare", "modifiche",
    "sem", "alterações",
    "zonder", "op", "te", "slaan", "wijzigingen",
    "sense", "desar", "canvis",
    "bez", "zapisywania", "zapisu", "zmian",
    "utan", "att", "ändringar",
    "uden", "at", "gemme", "ændringer",
    "uten", "å", "endringer",
    "tallentamatta",
    "uložení", "ukládání", "změn",
    "brez", "shranjevanja", "sprememb",
    "nélkül",
    "kaydetmeden",
    "без", "сохранения", "изменений",
    "збереження", "змін",
    "чувања", "измена",
    "せずに", "しないで",
    "不",
    "하지", "않고",
];

/// What is left without leaving the program.
#[rustfmt::skip]
pub(super) const INSIDE: &[&str] = &[
    "full", "screen", "fullscreen", "mode", "view", "preview", "group", "presentation", "slide",
    "show", "slideshow", "focus", "reader", "reading", "edit", "editing", "isolation", "kiosk",
    "meeting", "print", "picture", "pip", "zen", "split", "selection", "design", "compact",
    "distraction", "free", "theater", "theatre", "cinema", "overview", "outline",
    "plein", "écran", "aperçu", "avant", "impression", "groupe", "présentation", "diaporama",
    "réunion", "lecture", "sélection",
    "pantalla", "completa", "modo", "vista", "previa", "grupo", "presentación", "reunión", "imagen",
    "lectura", "selección",
    "schermo", "intero", "modalità", "anteprima", "stampa", "gruppo", "presentazione", "riunione",
    "lettura", "selezione",
    "tela", "cheia", "ecrã", "inteiro", "apresentação", "reunião", "leitura", "seleção", "no",
    "volledig", "scherm", "modus", "afdrukvoorbeeld", "groep", "presentatie", "leesmodus",
    "grup", "imatge", "sobre", "presentació",
    "trybu", "pełnoekranowego", "pełnego", "ekranu", "podglądu", "wydruku",
    "teljes", "képernyő", "képernyős", "képernyőből", "módból", "csoportból", "nyomtatási",
    "előnézetből", "kép", "képben",
    "celozaslonskega", "načina", "iz", "predogleda",
    "tam", "ekran", "ekrandan", "moddan", "modundan", "gruptan", "önizlemeden",
    "полноэкранного", "режима", "группы", "предварительного", "просмотра", "картинка", "картинке",
    "повноекранного", "режиму", "групи", "попереднього", "перегляду", "картинці",
    "целог", "екрана", "групе", "слике", "слици", "celog", "ekrana", "režima",
    "グループ", "から", "会議", "モード",
    "全屏", "全螢幕", "全荧幕", "模式", "预览", "預覽", "打印", "列印", "演示", "放映", "群组", "群組",
    "分组", "编辑", "編輯", "登录", "登入", "账号", "帳號", "画中画", "子母畫面", "畫面",
];

/// Words that only hold the others together, or say which one is meant when
/// it is the one in front.
#[rustfmt::skip]
pub(super) const SMALL: &[&str] = &[
    "the", "this", "from", "of", "to", "and", "now", "current", "active",
    "und", "das", "die", "den", "der", "dieses", "diesen", "diese", "aktuelles", "aktuellen",
    "aktuelle", "aktives", "aktiven", "aktive",
    "le", "la", "les", "l", "de", "du", "des", "d", "et", "cette", "cet", "ce", "actif",
    "actuelle", "actuel", "courante", "courant",
    "el", "los", "las", "del", "y", "esta", "este", "actual", "activa", "activo",
    "il", "lo", "gli", "i", "di", "da", "dal", "dallo", "dalla", "dalle", "e", "ed", "questa",
    "questo", "corrente", "attuale", "attiva",
    "o", "a", "os", "as", "do", "atual", "ativa", "ativo",
    "het", "dit", "deze", "van", "uit", "en", "huidige", "huidig", "actieve",
    "aquesta", "aquest",
    "z", "ze", "tę", "bieżące", "bieżącą", "aktywne", "aktywną",
    "och", "detta", "denna", "aktuellt", "aktuell", "aktiva",
    "og", "dette", "denne",
    "gjeldende",
    "ja", "tämä", "nykyinen",
    "toto", "tuto", "tento", "aktuální",
    "in", "trenutno", "trenutni",
    "s", "és", "az", "aktuális", "aktív",
    "ve", "bu", "geçerli",
    "из", "и", "с", "в", "это", "эту", "текущее", "текущую",
    "з", "і", "й", "та", "це", "цю", "поточне", "поточну",
    "у", "овај", "ову", "тренутну",
    "して", "する", "を", "の", "と", "この", "現在",
    "并", "並", "後", "后", "这个", "這個", "此", "当前", "目前", "當前", "的",
    "하고", "하기", "및", "을", "를", "후", "이", "현재",
];

/// Words for "and", each with the verbs of the languages that say it so. A
/// verb between one of them and an end of the name has nothing of its own
/// that it closes, so it is the window: "Apply and Close", "Close and Go On".
/// "And" itself, for which "&" can stand as well, goes with every verb.
#[rustfmt::skip]
pub(super) const AND: &[(&str, &[&str])] = &[
    ("und", &["schließen", "schliessen", "beenden", "verlassen"]),
    ("et", &["fermer"]),
    ("y", &["cerrar", "terminar", "finalizar"]),
    ("e", &["chiudi", "chiudere", "fechar", "terminar", "finalizar", "encerrar"]),
    ("en", &["sluiten", "sluit", "beëindigen", "verlaten"]),
    ("i", &["tanca", "zamknij", "zakończ", "zatvori", "završi"]),
    ("och", &["stäng", "avsluta"]),
    ("og", &["luk", "lukk", "afslut", "avslutt"]),
    ("ja", &["sulje", "lopeta", "poistu"]),
    ("a", &["zavřít", "ukončit"]),
    ("in", &["zapri", "končaj"]),
    ("és", &["bezárás", "bezárása"]),
    ("ve", &["kapat"]),
    ("и", &["закрыть", "завершить", "затвори", "заврши"]),
    ("і", &["закрити", "завершити"]),
    ("й", &["закрити", "завершити"]),
    ("та", &["закрити", "завершити"]),
];

/// The same where no space stands between the words, and the "and" that an
/// "&" was read as: "保存 & 关闭".
pub(super) const AND_UNSPACED: &[&str] = &[
    " and",
    "and ",
    "して",
    "てから",
    "後に",
    "并",
    "並",
    "后",
    "後",
    "和",
    "하고",
    "후",
    "및",
];

/// With one of these before it, a verb says when something is done and is
/// not what is done: "Save on Exit".
pub(super) const WHEN: &[&str] = &["on", "upon", "before", "al", "ao", "bij"];

/// With one of these behind it, it is part of a thing: "Copy Exit Code".
pub(super) const THING: &[&str] = &[
    "code", "codes", "status", "node", "nodes", "point", "points",
];
