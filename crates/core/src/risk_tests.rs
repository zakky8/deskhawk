use super::RiskKind::{Delete, Pay, Publish, Send};
use super::*;

fn kind(name: &str) -> Option<RiskKind> {
    risk_of("button", name, "").map(|risk| risk.kind)
}

/// The names of one language: those that are of a kind, and those that are
/// of none.
fn check(risky: &[(RiskKind, &[&str])], harmless: &[&str]) {
    for (expected, names) in risky {
        for name in *names {
            assert_eq!(kind(name), Some(*expected), "{name}");
        }
    }
    for name in harmless {
        assert_eq!(risk_of("button", name, ""), None, "{name}");
    }
}

#[test]
fn english() {
    check(
        &[
            (Send, &["Send", "Send now", "SEND", "Submit", "Resend code"]),
            (
                Delete,
                &[
                    "Delete",
                    "Delete forever",
                    "Remove",
                    "Empty Recycle Bin",
                    "Delete post",
                ],
            ),
            (
                Pay,
                &[
                    "Pay",
                    "Pay now",
                    "Place order",
                    "Place your order",
                    "Buy it now",
                    "Pay $12.50",
                    "Submit order",
                    "Send money",
                    "Order",
                    "Confirm and pay",
                    "Purchase",
                ],
            ),
            (Publish, &["Publish", "Post", "Publish now", "Post reply"]),
        ],
        &[
            "Sender",
            "Deleted items",
            "Sent",
            "Sending options",
            "Posts",
            "Postpone",
            "Payment methods",
            "Payee",
            "Purchase history",
            "Order history",
            "Published",
            "Publisher",
            "Undelete",
            "Sort order",
            "Buyer",
            "Removed",
            "Submitted",
            "Cancel",
            "Save",
            "OK",
            "",
        ],
    );
}

#[test]
fn german() {
    check(
        &[
            (
                Send,
                &[
                    "Senden",
                    "Jetzt senden",
                    "Absenden",
                    "E-Mail senden",
                    "Übermitteln",
                    "Abschicken",
                ],
            ),
            (
                Delete,
                &[
                    "Löschen",
                    "Endgültig löschen",
                    "LÖSCHEN",
                    "Loeschen",
                    "Papierkorb leeren",
                    "In den Papierkorb verschieben",
                    "Beitrag löschen",
                ],
            ),
            (
                Pay,
                &[
                    "Bezahlen",
                    "Zahlungspflichtig bestellen",
                    "Jetzt kaufen",
                    "Überweisen",
                    "Bestellung absenden",
                ],
            ),
            (Publish, &["Veröffentlichen", "Posten"]),
        ],
        &[
            "Absender",
            "Gesendet",
            "Gelöschte Elemente",
            "Sendung verfolgen",
            "Bestellungen",
            "Bezahlt",
            "Zahlungsarten",
            "Käufer",
            "Veröffentlicht",
            "Papierkorb",
            "Abbrechen",
            "Speichern",
        ],
    );
}

#[test]
fn french() {
    check(
        &[
            (
                Send,
                &[
                    "Envoyer",
                    "Envoyer le message",
                    "ENVOYER",
                    "Soumettre",
                    "Renvoyer le code",
                ],
            ),
            (
                Delete,
                &[
                    "Supprimer",
                    "Supprimer définitivement",
                    "Effacer",
                    "Vider la corbeille",
                    "Mettre à la corbeille",
                ],
            ),
            (
                Pay,
                &[
                    "Payer",
                    "Payer maintenant",
                    "Acheter",
                    "Passer la commande",
                    "Commander",
                    "Finaliser l’achat",
                    "Finaliser l'achat",
                ],
            ),
            (Publish, &["Publier", "Publier maintenant"]),
        ],
        &[
            "Expéditeur",
            "Envoyé",
            "Éléments envoyés",
            "Éléments supprimés",
            "Supprimé",
            "Mes commandes",
            "Moyens de paiement",
            "Acheteur",
            "Publié",
            "Publications",
            "Corbeille",
            "Annuler",
            "Enregistrer",
        ],
    );
}

#[test]
fn spanish() {
    check(
        &[
            (Send, &["Enviar", "Enviar ahora", "Envía", "Mandar"]),
            (
                Delete,
                &[
                    "Eliminar",
                    "Eliminar definitivamente",
                    "Borrar",
                    "Vaciar la papelera",
                    "Mover a la papelera",
                    "Quitar",
                ],
            ),
            (
                Pay,
                &[
                    "Pagar",
                    "Pagar ahora",
                    "Comprar",
                    "Realizar pedido",
                    "Tramitar pedido",
                    "Compra",
                    "Confirmar la compra",
                ],
            ),
            (Publish, &["Publicar", "Publicar ahora"]),
        ],
        &[
            "Remitente",
            "Enviado",
            "Enviados",
            "Elementos eliminados",
            "Mis pedidos",
            "Historial de compra",
            "Métodos de pago",
            "Comprador",
            "Publicado",
            "Carpeta pública",
            "Papelera",
            "Cancelar",
            "Guardar",
        ],
    );
}

#[test]
fn portuguese() {
    check(
        &[
            (Send, &["Enviar agora", "Submeter"]),
            (
                Delete,
                &[
                    "Excluir",
                    "Apagar",
                    "Excluir permanentemente",
                    "Remover",
                    "Esvaziar a lixeira",
                    "Mover para a lixeira",
                ],
            ),
            (
                Pay,
                &[
                    "Pagar com cartão",
                    "Finalizar compra",
                    "Fazer pedido",
                    "Confirmar o pagamento",
                    "Encomendar",
                    "Doar",
                ],
            ),
            (Publish, &["Postar", "Publicar post"]),
        ],
        &[
            "Remetente",
            "Enviadas",
            "Itens excluídos",
            "Meus pedidos",
            "Formas de pagamento",
            "Lixeira",
            "Postagens",
            "Pasta pública",
            "Cancelar",
            "Salvar",
        ],
    );
}

#[test]
fn italian() {
    check(
        &[
            (
                Send,
                &["Invia", "Invia ora", "INVIA", "Inviare", "Spedisci"],
            ),
            (
                Delete,
                &[
                    "Elimina",
                    "Elimina definitivamente",
                    "Cancella",
                    "Svuota il cestino",
                    "Sposta nel cestino",
                    "Rimuovi",
                ],
            ),
            (
                Pay,
                &[
                    "Paga",
                    "Paga ora",
                    "Acquista",
                    "Compra ora",
                    "Conferma l'ordine",
                    "Invia ordine",
                    "Compra",
                ],
            ),
            (Publish, &["Pubblica", "Pubblica ora", "Pubblicare"]),
        ],
        &[
            "Mittente",
            "Inviato",
            "Posta inviata",
            "Posta eliminata",
            "Elementi eliminati",
            "I miei ordini",
            "Metodi di pagamento",
            "Acquirente",
            "Cartella pubblica",
            "Pubblicato",
            "Cestino",
            "Ordina per nome",
            "Annulla",
            "Salva",
        ],
    );
}

#[test]
fn dutch() {
    check(
        &[
            (
                Send,
                &[
                    "Verzenden",
                    "Nu verzenden",
                    "Versturen",
                    "Verstuur bericht",
                    "Indienen",
                ],
            ),
            (
                Delete,
                &[
                    "Verwijderen",
                    "Definitief verwijderen",
                    "Prullenbak leegmaken",
                    "Naar prullenbak verplaatsen",
                    "Alles wissen",
                ],
            ),
            (
                Pay,
                &[
                    "Betalen",
                    "Nu betalen",
                    "Bestellen",
                    "Bestelling plaatsen",
                    "Afrekenen",
                    "Koop nu",
                    "Koop",
                ],
            ),
            (Publish, &["Publiceren", "Plaatsen", "Plaats bericht"]),
        ],
        &[
            "Afzender",
            "Verzonden",
            "Verwijderde items",
            "Bestellingen",
            "Betaald",
            "Te koop",
            "Koper",
            "Gepubliceerd",
            "Prullenbak",
            "Annuleren",
            "Opslaan",
            "Wissen",
        ],
    );
}

#[test]
fn hindi() {
    check(
        &[
            (Send, &["भेजें", "संदेश भेजें", "अभी भेजें", "सबमिट करें", "जमा करें"]),
            (
                Delete,
                &[
                    "हटाएं",
                    "हटाएँ",
                    "हमेशा के लिए हटाएं",
                    "मिटाएं",
                    "डिलीट करें",
                    "ट्रैश खाली करें",
                ],
            ),
            (
                Pay,
                &[
                    "भुगतान करें",
                    "अभी भुगतान करें",
                    "खरीदें",
                    "ख़रीदें",
                    "ऑर्डर करें",
                    "पैसे भेजें",
                ],
            ),
            (Publish, &["प्रकाशित करें", "पोस्ट करें", "पोस्ट"]),
        ],
        &[
            "भेजने वाला",
            "भेजे गए",
            "हटाए गए आइटम",
            "भुगतान के तरीके",
            "मेरे ऑर्डर",
            "खरीदार",
            "प्रकाशक",
            "प्रकाशित",
            "रद्द करें",
            "सहेजें",
            "पोस्ट देखें",
        ],
    );
}

#[test]
fn japanese() {
    check(
        &[
            (
                Send,
                &[
                    "送信",
                    "今すぐ送信",
                    "送信(S)",
                    "メールを送信する",
                    "送 信",
                    "送る",
                    "提出",
                ],
            ),
            (
                Delete,
                &[
                    "削除",
                    "完全に削除",
                    "削除(D)",
                    "消去",
                    "ごみ箱を空にする",
                    "ｺﾞﾐ箱を空にする",
                    "削除済みを削除",
                ],
            ),
            (
                Pay,
                &["支払う", "購入する", "今すぐ購入", "注文を確定する", "買う"],
            ),
            (
                Publish,
                &[
                    "公開",
                    "公開する",
                    "投稿",
                    "投稿する",
                    "ポストする",
                    "ポスト",
                ],
            ),
        ],
        &[
            "送信者",
            "送信済み",
            "送信済みアイテム",
            "送信トレイ",
            "未送信",
            "削除済みアイテム",
            "最近削除した項目",
            "購入履歴",
            "注文履歴",
            "お支払い方法",
            "購入者",
            "非公開",
            "公開日",
            "投稿者",
            "ポストカード",
            "ごみ箱",
            "キャンセル",
            "保存",
        ],
    );
}

#[test]
fn chinese() {
    check(
        &[
            (
                Send,
                &[
                    "发送",
                    "立即发送",
                    "发送(S)",
                    "发 送",
                    "提交",
                    "發送",
                    "傳送",
                    "立即傳送",
                ],
            ),
            (
                Delete,
                &[
                    "删除",
                    "永久删除",
                    "删除(D)",
                    "清空回收站",
                    "刪除",
                    "永久刪除",
                    "移除",
                    "删除已发送邮件",
                ],
            ),
            (
                Pay,
                &[
                    "支付",
                    "立即支付",
                    "付款",
                    "确认付款",
                    "立即购买",
                    "提交订单",
                    "立即購買",
                    "送出訂單",
                    "支付宝支付",
                ],
            ),
            (Publish, &["发布", "发表评论", "發佈", "發布", "發表"]),
        ],
        &[
            "发送者",
            "已发送",
            "已发送邮件",
            "已删除邮件",
            "已删除",
            "最近删除",
            "删除线",
            "支付方式",
            "付款方式",
            "支付宝",
            "购买记录",
            "已发布",
            "发布者",
            "已提交",
            "已傳送",
            "已刪除的項目",
            "寄件者",
            "發佈者",
            "购物车",
            "取消",
            "保存",
        ],
    );
}

#[test]
fn only_what_can_be_pressed_counts() {
    for role in ["button", "menuitem", "link", "splitbutton"] {
        assert!(risk_of(role, "Send", "").is_some(), "{role}");
    }
    for role in [
        "text", "edit", "document", "checkbox", "listitem", "tabitem", "window", "",
    ] {
        assert_eq!(risk_of(role, "Send", ""), None, "{role}");
        assert_eq!(risk_of(role, "OK", "Delete file?"), None, "{role}");
    }
}

#[test]
fn a_name_is_the_same_in_every_way_it_can_be_written() {
    for (name, expected) in [
        ("LO\u{308}schen", Delete),
        ("lo\u{308}schen", Delete),
        ("Loschen", Delete),
        ("Ｓｅｎｄ", Send),
        ("𝗦𝗲𝗻𝗱", Send),
        ("Ⓢⓔⓝⓓ", Send),
        ("Se\u{AD}nd", Send),
        ("Se\u{200B}nd", Send),
        ("S\u{301}end", Send),
        ("&Send", Send),
        ("Se&nd", Send),
        ("_Send", Send),
        ("Save&Send", Send),
        ("Save_and_send", Send),
        ("Send...", Send),
        ("Send…", Send),
        ("Send\tCtrl+Enter", Send),
        ("Send\n(3)", Send),
        ("✉ Send", Send),
        ("Place\u{A0}order", Pay),
        ("Place  order", Pay),
        ("\u{915}\u{94D}\u{937} हटाए\u{901}", Delete),
        ("पब्लिश", Publish),
        ("ここﾃﾞ削除", Delete),
        ("コ\u{3099}ミ箱を空にする", Delete),
        ("立即Pay", Pay),
        ("Send消息", Send),
    ] {
        assert_eq!(kind(name), Some(expected), "{name}");
    }
    // Every wide letter is its ordinary one, and so is every half of kana.
    assert_eq!(fold("ＡＺａｚ０９"), "azaz09");
    assert_eq!(fold("ｦｧｬｯｰｱﾜﾝｶﾞﾊﾟｳﾞ"), "ヲァャッーアワンガパヴ");
    assert_eq!(fold("ĲßŒÆ ﬁﬄ"), "ijssoeae fiffl");
}

#[test]
fn the_window_says_what_a_bare_yes_agrees_to() {
    let risk = |name: &str, title: &str| risk_of("button", name, title).map(|risk| risk.kind);
    for (name, title, expected) in [
        ("OK", "Delete file?", Delete),
        ("&Yes", "Confirm payment - pay 20 EUR", Pay),
        ("Yes, continue", "Send this message?", Send),
        ("Ja", "Datei löschen", Delete),
        ("Oui", "Supprimer le fichier", Delete),
        ("Sí", "Enviar mensaje", Send),
        ("Sim", "Excluir arquivo", Delete),
        ("Conferma", "Elimina il file", Delete),
        ("Doorgaan", "Bestand verwijderen", Delete),
        ("हाँ", "फ़ाइल हटाएं", Delete),
        ("はい(Y)", "ファイルの削除", Delete),
        ("是(Y)", "删除文件", Delete),
        ("確定", "刪除檔案", Delete),
    ] {
        assert_eq!(risk(name, title), Some(expected), "{name} in {title}");
    }
    // Any other name speaks for itself, whatever the window is called.
    for name in ["Cancel", "No", "Save", "Reply", "", "Yes to nothing"] {
        assert_eq!(risk(name, "Delete file?"), None, "{name}");
    }
    assert_eq!(risk("OK", "Deleted items"), None);
    // The name comes before the title.
    assert_eq!(risk("Send", "Delete file?"), Some(Send));
}

#[test]
fn the_word_is_one_of_the_list_and_not_of_the_screen() {
    let word = |name: &str| risk_of("button", name, "").unwrap().word;
    assert_eq!(word("SEND everything to Bob"), "send");
    assert_eq!(word("LOSCHEN"), "löschen");
    assert_eq!(word("PLACE   YOUR order!"), "place your order");
    assert_eq!(word("今すぐ送信"), "送信");
}

#[test]
fn every_entry_of_the_lists_is_of_use() {
    let mut all = Vec::new();
    let mut spare: Vec<String> = Vec::new();
    for (kind, words) in KINDS {
        for word in *words {
            // An entry finds itself, for its own kind or one looked at before.
            let found = super::named(word).unwrap_or_else(|| panic!("{word} finds nothing"));
            let place = |kind| KINDS.iter().position(|(other, _)| *other == kind);
            assert!(place(found.kind) <= place(*kind), "{word}");
            assert_eq!(fold(word), fold(&fold(word)), "{word}");
            // A longer entry that a shorter one of the same kind finds too
            // says nothing new.
            let mut others = words.iter().filter(|other| *other != word);
            let shorter = others.find(|other| Name::new(word).has(&Entry::new(other)));
            if let Some(shorter) = shorter {
                spare.push(format!("{word} ({shorter})"));
            }
            assert!(!all.contains(&(kind, fold(word))), "{word} is there twice");
            all.push((kind, fold(word)));
        }
    }
    assert!(spare.is_empty(), "{spare:?}");
    for (kind, word) in ALONE {
        assert_eq!(
            super::named(word).map(|risk| risk.kind),
            Some(*kind),
            "{word}"
        );
        let twice = format!("{word} {word}");
        assert_eq!(super::named(&twice), None, "{word} counts alone only");
    }
    for word in AGREE {
        assert_eq!(super::named(word), None, "{word}");
        assert!(agrees(word), "{word}");
    }
    for word in DONE.iter().chain(DONE_AT_END) {
        assert_eq!(super::named(word), None, "{word}");
        // Without its place in this list it would count.
        let folded = fold(word);
        let listed = KINDS.iter().flat_map(|(_, words)| *words);
        assert!(
            listed.clone().any(|w| folded.contains(&fold(w))),
            "{word} is not needed"
        );
    }
}

#[test]
fn a_very_long_name_is_read_to_its_end() {
    let name = format!("{} send", "word ".repeat(20_000));
    assert_eq!(kind(&name), Some(Send));
}

/// Taking a word out of a list is a decision. The names of the languages
/// above have most of the common ones, and this notices all the others.
#[test]
fn no_entry_is_lost_by_mistake() {
    let counts = [
        PAY.len(),
        DELETE.len(),
        SEND.len(),
        PUBLISH.len(),
        ALONE.len(),
        AGREE.len(),
    ];
    assert_eq!(counts, [221, 171, 57, 35, 33, 78]);
    for word in [
        "send",
        "resend",
        "submit",
        "delete",
        "erase",
        "remove",
        "discard",
        "uninstall",
        "purge",
        "wipe",
        "shred",
        "destroy",
        "pay",
        "buy",
        "donate",
        "checkout",
        "publish",
        "republish",
        "post",
        "repost",
    ] {
        let found = super::named(&format!("Now {word} it")).unwrap();
        assert_eq!(found.word, word);
    }
}

/// The more serious kind is the one that the box names.
#[test]
fn of_two_kinds_the_first_of_the_order_counts() {
    assert_eq!(kind("Delete and pay"), Some(Pay));
    assert_eq!(kind("Send or delete"), Some(Delete));
    assert_eq!(kind("Post and send"), Some(Send));
}

#[test]
fn names_that_were_missed_once() {
    check(
        &[
            (
                Pay,
                &[
                    "Purchase $9.99",
                    "Purchase for $9.99",
                    "Order $20",
                    "Order \u{b7} $12.99",
                    "Order US$20",
                    "Order\tCtrl+O",
                    "Compra por 5 \u{20ac}",
                    "Purchase ticket",
                    "Purchase license",
                    "Checkout",
                    "Check out",
                    "Proceed to checkout",
                    "Transfer",
                    "Confirm transfer",
                    "Subscribe",
                    "Upgrade now",
                    "Book now",
                    "Zur Kasse",
                    "送金",
                    "お支払い",
                    "汇款",
                    "充值",
                    "去结算",
                    "付款人民币100元",
                    "注文内容を確定する",
                ],
            ),
            (
                Delete,
                &[
                    "Don't Save",
                    "Don\u{2019}t Save",
                    "Do not save",
                    "Nicht speichern",
                    "Ne pas enregistrer",
                    "Empty Deleted Items",
                    "Empty Folder",
                    "Factory reset",
                    "Reset this PC",
                    "Format disk",
                    "Format",
                    "Clear all",
                    "Clear All History",
                    "Clear all data",
                    "Wipe all data",
                    "Verplaats naar prullenmand",
                    "Trasladar a la Papelera",
                    "ゴミ箱に入れる",
                    "丢到垃圾桶",
                    "删除线程",
                    "删除线上数据",
                    "刪除線上資料",
                    "删除线索",
                ],
            ),
            (Send, &["Reply all", "发送人民币红包", "提交时间表"]),
            (
                Publish,
                &[
                    "Share",
                    "Tweet",
                    "Comment",
                    "Teilen",
                    "Partager",
                    "分享",
                    "共有",
                    "发布时间线",
                ],
            ),
        ],
        &[
            "Purchase history 2024",
            "Order by date",
            "Share price",
            "Comments",
            "Transfers",
            "修改付款人",
            "付款人: Ada",
            "发布日期 2024",
            "注文内容(D)",
            "共有フォルダー",
        ],
    );
    // A menu "Format" formats no disk, but an item that says so does.
    assert_eq!(risk_of("menuitem", "Format", ""), None);
    assert!(risk_of("menuitem", "Format disk", "").is_some());
}

/// The names that docs/safety.md gives as examples of what is asked about
/// without need, and of what is missed.
#[test]
fn the_examples_of_the_safety_page_are_true() {
    let too_often = [
        "Send to Back",
        "Zahlen",
        "Checkout branch",
        "Clear all filters",
    ];
    for name in too_often {
        assert!(kind(name).is_some(), "{name}");
    }
    assert!(risk_of("link", "How to pay less tax", "").is_some());
    for name in ["DeleteButton", "btnSend", "Sender", "Order history"] {
        assert_eq!(kind(name), None, "{name}");
    }
}

/// Letters that look like the Latin ones, and what is not seen.
#[test]
fn what_looks_like_a_risky_word_counts_as_it() {
    for (name, expected) in [
        ("D\u{435}lete", Delete),
        ("S\u{435}nd", Send),
        ("P\u{430}y", Pay),
        ("P\u{3bf}st", Publish),
        // Every letter of another script: capitals too.
        ("\u{420}\u{430}\u{443}", Pay),
        ("\u{420}\u{41e}\u{405}\u{422}", Publish),
        ("立即\u{420}ay", Pay),
        ("\u{1d05}\u{1d07}\u{29f}\u{1d07}\u{1d1b}\u{1d07}", Delete),
        ("\u{1f142}\u{1f134}\u{1f13d}\u{1f133}", Send),
        ("\u{1e0c}elete", Delete),
        ("Po\u{fb06}", Publish),
        ("Se\u{ff06}nd", Send),
        ("Se\u{2011}nd", Send),
        ("De\u{947}lete", Delete),
    ] {
        assert_eq!(kind(name), Some(expected), "{name:?}");
    }
    for c in [
        '\u{200b}',
        '\u{2010}',
        '\u{2011}',
        '\u{2065}',
        '\u{206a}',
        '\u{2800}',
        '\u{3164}',
        '\u{ffa0}',
        '\u{115f}',
        '\u{180b}',
        '\u{17b4}',
        '\u{17b5}',
        '\u{20d2}',
        '\u{20e3}',
        '\u{1ab0}',
        '\u{1dc0}',
        '\u{1d173}',
        '\u{e0020}',
        '\u{e0041}',
        '\u{e0100}',
    ] {
        for name in [
            format!("Del{c}ete"),
            format!("Delete{c}"),
            format!("{c}Delete"),
        ] {
            assert_eq!(kind(&name), Some(Delete), "{name:?}");
        }
        // One that stands between two words does not make one of them.
        if can_split(c) {
            let name = format!("Delete{c}file");
            assert_eq!(kind(&name), Some(Delete), "{name:?}");
        }
    }
    // Words of those scripts stay what they are.
    for name in ["Отправитель", "Почта", "Сохранить", "Ταχυδρομείο", "भेजे गए"]
    {
        assert_eq!(kind(name), None, "{name}");
    }
}

#[test]
fn a_longer_yes_agrees_as_well() {
    for name in [
        "Yes to All",
        "Yes to &all",
        "Yes, I agree",
        "Accept",
        "Accepter",
        "Akzeptieren",
        "Ja, alle",
        "Oui pour tout",
        "S\u{ed} a todo",
        "はい、続ける",
        "是，继续",
        "全部是(A)",
    ] {
        let found = risk_of("button", name, "Delete file?");
        assert_eq!(found.map(|risk| risk.kind), Some(Delete), "{name}");
        assert_eq!(risk_of("button", name, "Notes"), None, "{name}");
    }
    for name in ["Yes to", "All", "いいえ", "不是", "是不是", "OK Computer"] {
        assert_eq!(risk_of("button", name, "Delete file?"), None, "{name}");
    }
}
