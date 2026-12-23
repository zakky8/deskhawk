//! The rule of `closing.rs`: which items close the window or end its program.

use super::*;
use crate::Rect;

fn window(app: &str, title: &str) -> WindowInfo {
    WindowInfo {
        id: 0x10,
        title: title.into(),
        app: app.into(),
        pid: 7,
        rect: Rect::new(0, 0, 800, 600),
        focused: true,
        minimized: false,
        accessible: true,
    }
}

fn refusal(name: &str, shortcut: &str, aid: &str, window: &WindowInfo) -> Option<String> {
    let item = Element {
        r: "e1".into(),
        role: "menuitem".into(),
        name: name.into(),
        value: None,
        rect: Rect::new(0, 0, 80, 20),
        depth: 2,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: Vec::new(),
        actions: vec!["invoke".into()],
        aid: aid.into(),
    };
    close_refusal(&item, shortcut, window, "alt+f4")
}

fn notes(name: &str) -> bool {
    refusal(name, "", "", &window("notes", "todo.txt - Fine Notes")).is_some()
}

#[test]
fn an_item_that_closes_the_window_is_told_by_its_name() {
    for name in [
        "Close",
        "Close Window",
        "Close All...",
        "Close Other Windows",
        "Close Tab",
        "Close All Tabs",
        "Close Program",
        "Close Notes",
        "Exit",
        "E&xit",
        "quit",
        "Quit Notes",
        "Exit Fine Notes",
        "Exit Something Else",
        "Exit Application",
        "Save-Exit",
        "Save && Exit",
        "Salir de Notes",
        "Quitter l'application",
        "Fine Notes beenden",
        "Programm beenden",
        "Schließen",
        "終了(X)",
        "退出 (Q)",
        "アプリケーションの終了",
        "Notesを終了",
        "終了する(X)",
        "Notes を終了する",
        "適用して終了する",
        "ウィンドウを閉じる",
        "关闭窗口",
        "창 닫기",
        "Tab schließen",
        "Fermer l'onglet",
        "Lap bezárása",
        "タブを閉じる",
        "关闭标签页",
        "Delete Frame",
    ] {
        assert!(notes(name), "{name}");
    }
    for name in [
        "Close Others",
        "Close Other Tabs",
        "Save",
        "Exit Full Screen",
        "Exit Group",
        "Quitter le mode plein écran",
        "Aufnahme beenden",
        "Closed Captions",
        "Disclose",
        "Existing Files",
        "New\tCtrl+N",
        "録画を終了",
        "他のタブを閉じる",
        "退出全屏模式",
        "關閉檔案",
        "",
    ] {
        assert!(!notes(name), "{name}");
    }
}

/// Windows, tabs and programs, one and all of them, saved first and not.
#[test]
fn an_item_that_closes_the_window_is_told_in_every_language() {
    #[rustfmt::skip]
    let names = [
        "Close All Incognito Windows", "Close Current Tab", "Close Active Tab", "Save and Close",
        "Save & Close", "Save && Close", "Apply and Close", "Close and Return to Microsoft Excel",
        "Close Without Saving", "Quit Without Saving", "Close to Tray", "End Program",
        "Fen&ster schließen", "Fenster schliessen", "SCHLIESSEN", "Alle Inkognitofenster schließen",
        "Alle Tabs schließen", "Speichern und schließen", "Schließen ohne Speichern",
        "Beenden ohne Speichern", "Anwenden und beenden", "Programm verlassen", "Ende",
        "Fe&rmer la fenêtre", "Fermer toutes les fenêtres", "Fermer tous les onglets",
        "Tout fermer", "Enregistrer et fermer", "Fermer sans enregistrer",
        "Cerrar ventanas", "Cerrar todas las pestañas", "Guardar y cerrar", "Cerrar sin guardar",
        "Chiudi finestre", "Chiudi tutte le schede", "Salva e chiudi", "Chiudi senza salvare",
        "Uscita",
        "Fechar janelas", "Fechar todas as guias", "Fechar todos os separadores",
        "Salvar e fechar", "Fechar sem salvar",
        "Vensters sluiten", "Alle tabbladen sluiten", "Opslaan en sluiten",
        "Sluiten zonder op te slaan", "Programma verlaten",
        "Tanca les finestres", "Tanca totes les pestanyes", "Desa i tanca", "Tanca-ho tot",
        "Zamknij okna", "Zamknij wszystkie karty", "Zapisz i zamknij", "Zamknij bez zapisywania",
        "Koniec programu",
        "Stäng alla inkognitofönster", "Stäng alla flikar", "Spara och stäng",
        "Stäng utan att spara",
        "Luk alle vinduer", "Luk alle faner", "Gem og luk", "Luk uden at gemme",
        "Lukk alle vinduer", "Lukk alle faner", "Lagre og lukk", "Lukk uten å lagre",
        "Sulje kaikki ikkunat", "Sulje kaikki välilehdet", "Tallenna ja sulje",
        "Sulje tallentamatta", "Poistu",
        "Zavřít okna", "Zavřít všechny karty", "Uložit a zavřít", "Zavřít bez uložení",
        "Zapri okna", "Zapri vse zavihke", "Shrani in zapri", "Zapri brez shranjevanja",
        "Ablakok bezárása", "Az összes lap bezárása", "Mentés és bezárás",
        "Bezárás mentés nélkül",
        "Pencereleri kapat", "Tüm sekmeleri kapat", "Kaydet ve kapat", "Kaydetmeden kapat",
        "PENCEREYİ KAPAT", "HEPSİNİ KAPAT", "ÇIKIŞ",
        "Закрыть окна", "Закрыть все вкладки", "Сохранить и закрыть", "Закрыть без сохранения",
        "Завершение работы",
        "Закрити вікна", "Закрити всі вкладки", "Зберегти і закрити", "Закрити без збереження",
        "Завершити роботу",
        "Затвори прозоре", "Затвори све картице", "Сачувај и затвори", "Изађи", "Излаз",
        "Zatvori prozor", "Izađi", "&Close Tab (Затвори картицу)",
        "すべてのシークレット ウィンドウを閉じる", "すべてのタブを閉じる", "保存して閉じる",
        "適用して閉じる", "保存せずに閉じる", "このプログラムを終了",
        "关闭所有无痕式窗口", "关闭所有标签页", "關閉所有分頁", "关闭当前标签页", "全部关闭",
        "保存并关闭", "儲存並關閉", "不保存关闭",
        "창 모두 닫기", "탭 모두 닫기", "저장 후 닫기", "저장하지 않고 닫기", "나가기",
    ];
    for name in names {
        assert!(notes(name), "{name}");
    }
}

/// An "&" or "_" can mark a key in a name and can also stand between two of
/// its words, with no space beside it.
#[test]
fn two_words_joined_by_a_sign_that_can_mark_a_key_are_two_words() {
    for name in [
        "Save&Exit",
        "Save&Close",
        "Save_Exit",
        "Save_Close",
        "Save&exit",
        "save&close",
        "SAVE&EXIT",
        "SAVE_CLOSE",
        "Save&Exit...",
        "Save&Exit\tCtrl+E",
        "&Save&Exit",
        "Save&&Exit",
        "Save__Exit",
        "Save_and_Exit",
        "Apply&Close",
        "OK&Close",
        "Close&Reopen",
        "Exit&Save",
        "Quit&Relaunch",
        "Close_All",
        "Close_Window",
        "close_all_windows",
        "quit_app",
        "Save_Exit...",
        "Save_Exit (X)",
        "Speichern&Schließen",
        "Speichern&Beenden",
        "Enregistrer&Quitter",
        "Guardar&Salir",
        "保存&終了",
        "保存 & 关闭",
        "保存&&关闭",
        "关闭 & 保存",
        "儲存 & 關閉",
        "保存 & 閉じる",
        "저장 & 닫기",
        "保存 & 结束(&X)",
        // The mark of a key stays one, wherever it is in the word.
        "E&xit",
        "E&XIT",
        "Ex_it",
        "Clos&e",
        "C&LOSE",
        "_Close",
        "&Quit",
    ] {
        assert!(notes(name), "{name}");
    }
    for name in [
        "&Save",
        "S&ave As",
        "S_ave As...",
        "Save_As",
        "Find&Replace",
        "Copy&Paste",
        "Cut_Paste",
        "R&D",
        "Q&A",
        "Drag && Drop",
        "Print&Fold",
        // What is left of the mark or right of it is no word by itself.
        "F&ix",
        "F_ix",
        "Quick F&ix...",
        "S_ix",
        "Pref&ix",
        "F&IX",
        "Drag && F&ix",
        "Close&d Captions",
        "Dis&close",
        "Un&luk",
        "Aan&sluiten",
        "Uit&sluiten",
        "Aus&schließen",
        "Ren&fermer",
        // With a space in its place, these are pressed as well.
        "Close_Project",
        "Save_on_Exit",
        "Exit_Full_Screen",
        "Exit_Code",
        // A file of a person, in a list of the last ones.
        "1 test_quit_button.py",
        "2 Exit_Interview.docx",
        "2 close_window.c",
        "2 close__window.c",
        "3 quit_app.py",
        "4 exit_app.js",
        "1 save_exit.log",
        "2 close_window",
        "save_exit.app",
    ] {
        assert!(!notes(name), "{name}");
    }
}

#[test]
fn the_mark_of_a_key_can_be_before_any_letter() {
    for (name, closes) in [
        ("Exit", true),
        ("Close Window", true),
        ("Save and Close", true),
        ("Fenster schließen", true),
        ("Save As", false),
        ("Fix All", false),
        ("Disclose", false),
        ("Closed Captions", false),
        ("Exit Full Screen", false),
        ("Fix Prefix", false),
    ] {
        for (at, _) in name.char_indices() {
            for mark in ["&", "_"] {
                let marked = format!("{}{mark}{}", &name[..at], &name[at..]);
                assert_eq!(notes(&marked), closes, "{marked}");
            }
        }
    }
}

/// Some programs show a shortcut of one key without a modifier in the name.
#[test]
fn a_key_alone_behind_the_name_is_no_part_of_it() {
    for name in [
        "Close (Esc)",
        "Close [Esc]",
        "Close Esc",
        "Close(ESC)",
        "Clos&e (Escape)",
        "Close (F10)",
        "Close F4",
        "Close Window (F24)",
        "Beenden (F10)",
    ] {
        assert!(notes(name), "{name}");
    }
    for name in [
        "Close Panel (Esc)",
        "Close Panel F6",
        "Exit Full Screen (F11)",
        "Exit Full Screen Esc",
        // None of these is a key.
        "Close (F25)",
        "Close (F0)",
        "Close (Fx)",
        "Esc",
        "F10",
        "(F10)",
    ] {
        assert!(!notes(name), "{name}");
    }
}

/// A plain "Restart" starts something in the program again as often as the
/// program: a process, a service, a game.
#[test]
fn an_item_that_starts_something_again_is_pressed_unless_it_updates_the_program() {
    for name in ["Force Close", "Force Close Window", "Restart to Update"] {
        assert!(notes(name), "{name}");
    }
    for name in [
        "Restart",
        "&Restart...",
        "Restart (F5)",
        "Relaunch",
        "Force Close Panel",
        "Force Reload",
        "Restart Server",
        "Restart Kernel",
        "Restart Numbering",
        "Relaunch Task",
        "Restart to Update Server",
    ] {
        assert!(!notes(name), "{name}");
    }
}

/// What these close or leave is something in the window.
#[test]
fn an_item_that_closes_something_else_is_pressed_in_every_language() {
    #[rustfmt::skip]
    let names = [
        "Exit Print Preview", "Exit Picture in Picture", "Exit Split View", "Save on Exit",
        "Save Settings on Exit", "Copy Exit Code", "Close Side Panel", "Close Project",
        "Close Tabs to the Right", "Close Reading Mode ($1)", "Close Group", "Exit Code",
        "Gruppe verlassen", "Vollbildmodus beenden", "Andere Tabs schließen",
        "Seitenleiste schließen", "Bild im Bild beenden",
        "Quitter le groupe", "Quitter le mode lecture", "Fermer les autres onglets",
        "Fermer la session",
        "Salir del grupo", "Salir del modo imagen en imagen", "Cerrar las demás pestañas",
        "Guardar al salir", "Cerrar sesión",
        "Esci da Picture in picture", "Esci da schermo intero", "Chiudi le altre schede",
        "Sair do grupo", "Sair de ecrã no ecrã", "Sair do modo tela cheia", "Salvar ao sair",
        "Groep verlaten", "Scherm-in-scherm afsluiten", "Andere tabbladen sluiten",
        "Surt del grup", "Surt de la pantalla completa", "Tanca les altres pestanyes",
        "Opuść grupę", "Wyjdź z trybu pełnoekranowego", "Zamknij inne karty",
        "Avsluta helskärmsläge", "Stäng andra flikar", "Stäng sidopanelen",
        "Afslut fuld skærm", "Luk alle andre faner",
        "Avslutt fullskjerm", "Lukk andre faner",
        "Poistu ryhmästä", "Sulje muut välilehdet",
        "Opustit skupinu", "Ukončit režim celé obrazovky", "Zavřít ostatní karty",
        "Zapusti skupino", "Izhod iz celozaslonskega načina", "Zapri druge zavihke",
        "Kilépés a csoportból", "Kilépés a teljes képernyős módból", "A többi lap bezárása",
        "Gruptan çık", "Tam ekran modundan çık", "Diğer sekmeleri kapat",
        "Покинуть группу", "Выйти из полноэкранного режима", "Закрыть другие вкладки",
        "Выйти из режима \"Картинка в картинке\"",
        "Вийти з групи", "Вийти з повноекранного режиму", "Закрити інші вкладки",
        "Напусти групу", "Изађи из целог екрана", "Затвори друге картице",
        "グループから退出", "グループから退出する", "録画を終了する", "全画面表示を終了", "サイドパネルを閉じる",
        "退出分组", "退出“画中画”模式", "关闭其他标签页", "关闭应用通知", "關閉側邊面板",
        "그룹 나가기", "전체화면 종료", "다른 탭 닫기", "앱 알림 닫기",
    ];
    for name in names {
        assert!(!notes(name), "{name}");
    }
}

/// The items `Close`, `Exit` and `Save-Exit` of one editor, vim 9.1, in
/// languages it is translated to.
#[test]
fn the_names_one_editor_gives_them_in_many_languages_are_known() {
    #[rustfmt::skip]
    let names = [
        "&Tanca", "&Surt", "Desa i s&urt", "&Zavřít", "&Ukončit", "U&ložit a ukončit",
        "Luk", "Afslut", "Gem-afslut", "S&chließen", "&Beenden", "Speichern und Be&enden",
        "&Cerrar", "&Salir", "Gua&rdar y salir", "&Sulje", "&Lopeta", "Tall&enna ja lopeta",
        "&Fermer", "&Quitter", "En&registrer et quitter", "Be&zárás", "&Kilépés",
        "Mentés és k&ilépés", "&Chiudi", "&Esci", "Sa&Lva ed esci", "閉じる(&C)", "終了(&X)",
        "保存して終了(&V)", "닫기(&C)", "끝내기(&x)", "저장하고 끝내기(&v)", "&Sluiten",
        "&Afsluiten", "Bewaren en Afsluiten", "L&ukk", "&Avslutt", "Lagre o&g avslutt",
        "&Zamknij", "&Wyjście", "W&yjście z zapisem", "&Закрыть", "В&ыход",
        "Сохра&нить и выйти", "&Zapri", "&Izhod", "Shrani in &končaj", "&Затвори", "К&рај",
        "Сачувај и за&врши", "S&täng", "&Avsluta", "Spara &och avsluta", "Ka&pat", "Çı&k",
        "Kaydet &ve Çık", "&Закрити", "&Вихід", "Записати і ви&йти", "关闭(&C)", "退出(&X)",
        "保存并退出(&V)", "關閉(&C)", "離開(&X)", "儲存並離開(&V)",
    ];
    for name in names {
        assert!(notes(name), "{name}");
    }
}

#[test]
fn a_word_in_the_title_is_not_the_programs_name() {
    let exits = |name: &str, app: &str, title: &str| refusal(name, "", "", &window(app, title));
    for title in [
        "Screenshot 2026.png - Viewer",
        "Full Screen Test.odt",
        "Focus group.odp",
    ] {
        assert!(
            exits("Exit Full Screen", "viewer", title).is_none(),
            "{title}"
        );
        assert!(exits("Exit Group", "viewer", title).is_none(), "{title}");
    }
    // Here it is.
    assert!(exits("Quit Preview", "Preview", "letter.pdf").is_some());
    assert!(exits("Quit Focus", "focus.exe", "").is_some());
    assert!(exits("Exit Group Show", "gs", "Plan - Group Show").is_some());
    assert!(exits("Writer beenden", "soffice", "a.odt \u{2014} Libre Writer").is_some());
    assert!(exits("Close VM", "qemu", "VM").is_some());
    assert!(exits("Aufnahme beenden", "rec", "Aufnahme 3 - Recorder").is_none());
    assert!(exits("Close 2", "viewer", "Plan - Viewer 2").is_none());
}

#[test]
fn it_is_told_by_a_shortcut_or_an_id_too() {
    let own = window("notes", "todo.txt - Fine Notes");
    for shortcut in [
        "Alt+F4",
        "ctrl+q",
        "q;<Alt>f:q;<Primary>q",
        "cmd+shift+w",
        "cmd+w",
        "ctrl+w",
        "Ctrl+Shift+W",
        "Shift+Ctrl+W",
        "<Shift><Primary>w",
        "Strg+Umschalt+Q",
        "Ctrl+Maj+W",
        "Ctrl+F4",
        "Ctrl+Q, Alt+F4",
        "Ctrl+Q;Ctrl+W, S",
        "Alt-F4",
    ] {
        assert!(
            refusal("Weg damit", shortcut, "", &own).is_some(),
            "{shortcut}"
        );
    }
    for name in [
        "Bestand weg\tAlt+F4",
        "Ganz weg\tStrg+Q",
        "Weg damit Alt+F4",
        "Close Window Ctrl+Shift+W",
        "Close File Ctrl+W",
        "Weg damit Umschalt+Strg+W",
        "Weg damit (Ctrl+W)",
        "Weg damit [Alt+F4]",
        "Weg damit Ctrl + Shift + W",
        "Weg damit\tAlt-F4",
        // What stands behind the tab is no part of the name.
        "Close\tEsc",
        "Weg damit \u{21e7}\u{2318}W",
        // The keys are none of the things it names.
        "Close (Ctrl+B)",
    ] {
        assert!(refusal(name, "", "", &own).is_some(), "{name}");
    }
    for (name, shortcut) in [
        ("Weg damit", "ctrl+n"),
        ("Weg damit", "Shift+Ctrl+N"),
        ("Weg damit", "Shift+W"),
        ("Zoom 1+1", ""),
        ("Zoom (1+1)", ""),
        ("Zoom Ctrl-Shift", ""),
        // One stroke of several closes nothing by itself.
        ("Solution Explorer", "Ctrl+W, S"),
        ("Bookmark Window", "Ctrl+K, Ctrl+W"),
        ("Delete to Mark\tCtrl+K, Ctrl+W", ""),
        ("Search", "Ctrl+Q, S"),
        ("Search", "Alt+F, X;Ctrl+Q, S"),
        ("Close Panel Ctrl+B", ""),
        ("Weg damit", ""),
    ] {
        assert!(refusal(name, shortcut, "", &own).is_none(), "{name}");
    }
    for id in ["performClose:", "terminate:", "61536", "Item 61536"] {
        assert!(refusal("Weg damit", "", id, &own).is_some(), "{id}");
    }
}

#[test]
fn an_item_that_hides_other_programs_is_refused_by_its_id_or_shortcut() {
    let own = window("notes", "Notes");
    for (shortcut, id) in [
        ("", "hideOtherApplications:"),
        ("cmd+alt+h", "menuItemHit:"),
        ("\u{2325}\u{2318}H", ""),
    ] {
        assert_eq!(
            refusal("Nur dieses Fenster", shortcut, id, &own).unwrap(),
            "e1 hides the windows of every other program, and a step is for one window"
        );
    }
    // This one is about its own window, and `verdict` says what it hid.
    assert!(refusal("Hide Notes", "cmd+h", "hide:", &own).is_none());
}

#[test]
fn the_refusal_names_the_chord_that_does_the_same() {
    let own = window("notes", "Notes");
    let ends = |name: &str, shortcut: &str| {
        let text = refusal(name, shortcut, "", &own).unwrap();
        text.rsplit(", then key ").next().unwrap().to_string()
    };
    // The Close of a program with tabs closes one of them.
    assert_eq!(ends("Close", "Ctrl+W"), "ctrl+w");
    assert_eq!(ends("Close\tCtrl+F4", ""), "ctrl+f4");
    assert_eq!(ends("Toggle Comment", "Ctrl+Q"), "ctrl+q");
    assert_eq!(ends("Quit", "q;<Alt>f:q;<Primary>q"), "ctrl+q");
    assert_eq!(ends("Close Window", "<Shift><Primary>w"), "ctrl+shift+w");
    assert_eq!(ends("Quit", "Meta+Q"), "win+q");
    assert_eq!(ends("Exit", ""), "alt+f4");
    assert_eq!(ends("Exit", "x;<Alt>f:x;"), "alt+f4");
    // Two strokes, which do it only together, and the way to it by letters.
    assert_eq!(ends("Exit", "Ctrl+X, Ctrl+C"), "alt+f4");
    assert_eq!(ends("Close All", "Ctrl+K Ctrl+W"), "alt+f4");
    assert_eq!(ends("Exit", "Ctrl+Q;Alt+F, X"), "ctrl+q");
    // The letter marked in "&Quit", as Qt tells it.
    assert_eq!(ends("Quit", "Alt+Q"), "alt+f4");
    assert_eq!(
        refusal("Exit", "", "", &own).unwrap(),
        "e1 can close the whole window or end the program, going by its name; \
         to do that on purpose: focus 0x10, then key alt+f4"
    );
}

#[test]
fn the_same_name_can_be_written_in_more_than_one_way() {
    for (a, b) in [
        ("Save As...", "save as"),
        ("E&xit\tAlt+F4", "Exit"),
        ("終了(X)", "終了"),
        ("Close Window Alt+F4", "close window"),
    ] {
        assert!(same_name(a, b), "{a}");
    }
    for (a, b) in [
        ("Save As...", "Save"),
        ("Print Preview", "print"),
        ("New", ""),
    ] {
        assert!(!same_name(a, b), "{a}");
    }
}
