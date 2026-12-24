//! The words by which `risk.rs` tells a control that sends, deletes, pays or
//! publishes, in ten languages.
//!
//! One line or more for each language, in this order: English, German,
//! French, Spanish, Portuguese, Italian, Dutch, Hindi, Japanese, Chinese
//! (simplified, then traditional). A word stands in the first language that
//! has it, and a language without a word of its own has no line.
//!
//! A word is written here as people write it. Case, accents and the other
//! things that `risk.rs` takes away make no difference, so "envoyé" (sent)
//! reads like "envoye", and a form that would then be the same as one that
//! says that something is done is left out.
//!
//! In Latin and Devanagari script the words of an entry have to stand in the
//! name one after the other, each of them whole. In Japanese and Chinese an
//! entry can stand anywhere in the name.

/// It costs money, or orders something. Looked at first: "Submit order" is
/// more than something that is sent.
#[rustfmt::skip]
pub(super) const PAY: &[&str] = &[
    "pay", "buy", "donate",
    "place order", "place your order", "place my order", "place the order", "order now",
    "submit order", "submit your order", "submit my order", "confirm order",
    "confirm your order", "confirm my order", "complete order", "complete your order",
    "complete my order", "send order", "purchase now", "complete purchase",
    "complete your purchase", "confirm purchase", "confirm your purchase", "make purchase",
    "confirm payment", "make payment", "make a payment", "submit payment", "complete payment",
    "send payment", "send money", "transfer money", "transfer funds", "place bid",
    "place your bid", "confirm bid",
    "checkout", "purchase ticket", "purchase tickets", "purchase license", "purchase licence",
    "purchase item", "purchase items", "purchase this", "purchase the", "purchase a",
    "complete my purchase", "confirm transfer", "subscribe now", "upgrade now", "book now",
    "bezahlen", "zahlen", "kaufen", "bestellen", "überweisen", "ueberweisen", "spenden",
    "bestellung abschicken", "bestellung absenden", "bestellung aufgeben",
    "bestellung bestätigen", "kauf abschließen", "kauf bestätigen", "zahlung bestätigen",
    "zur kasse", "jetzt buchen",
    "payer", "payez", "acheter", "achetez", "commander", "commandez", "passer commande",
    "passer la commande", "passer ma commande", "valider la commande", "valider ma commande",
    "confirmer la commande", "confirmer ma commande", "finaliser la commande",
    "finaliser ma commande", "valider le paiement", "confirmer le paiement",
    "effectuer le paiement", "confirmer l'achat", "finaliser l'achat", "faire un don",
    "effectuer le virement", "envoyer de l'argent",
    "pagar", "comprar", "realizar pedido", "realizar el pedido", "hacer pedido",
    "hacer el pedido", "confirmar pedido", "confirmar el pedido", "tramitar pedido",
    "finalizar pedido", "enviar pedido", "pedir ahora", "finalizar compra",
    "finalizar la compra", "confirmar compra", "confirmar la compra", "realizar pago",
    "realizar el pago", "confirmar pago", "confirmar el pago", "enviar dinero",
    "transferir dinero", "donar",
    "fazer pedido", "fazer o pedido", "confirmar o pedido", "finalizar o pedido",
    "encomendar", "finalizar a compra", "confirmar a compra", "confirmar pagamento",
    "confirmar o pagamento", "efetuar pagamento", "efetuar o pagamento",
    "realizar pagamento", "enviar dinheiro", "transferir dinheiro", "doar",
    "paga", "pagare", "acquista", "acquistare", "comprare", "compra ora", "compra adesso",
    "compra subito", "compralo subito", "ordina ora", "ordina adesso", "conferma ordine",
    "conferma l'ordine", "completa ordine", "completa l'ordine", "effettua ordine",
    "effettua l'ordine", "invia ordine", "invia l'ordine", "conferma acquisto",
    "conferma l'acquisto", "completa l'acquisto", "conferma pagamento",
    "conferma il pagamento", "effettua pagamento", "effettua il pagamento", "invia denaro",
    "dona",
    "betalen", "betaal", "afrekenen", "kopen", "koop nu", "bestel",
    "bestelling plaatsen", "plaats bestelling", "bestelling bevestigen",
    "betaling bevestigen", "aankoop bevestigen", "geld overmaken", "doneren", "doneer",
    "भुगतान करें", "भुगतान कीजिए", "पेमेंट करें", "पे करें", "खरीदें", "ऑर्डर करें", "ऑर्डर दें",
    "दान करें", "पैसे भेजें",
    "支払う", "支払いを確定", "支払いを実行", "支払いを完了", "決済する", "決済を確定", "購入",
    "注文", "買う", "振り込む", "振込を実行", "寄付する",
    "送金", "レジに進む", "チェックアウト",
    "支付", "付款", "购买", "下单", "提交订单", "转账", "缴费", "捐款", "捐赠",
    "汇款", "充值", "结算", "结账", "立即订购",
    "購買", "下單", "提交訂單", "送出訂單", "轉帳", "轉賬", "繳費", "捐贈",
    "匯款", "儲值", "結算", "結帳", "立即訂購",
];

/// Something is taken away, for good or into a bin.
#[rustfmt::skip]
pub(super) const DELETE: &[&str] = &[
    "delete", "erase", "remove", "discard", "uninstall", "purge", "move to trash",
    "move to the trash", "move to bin", "move to the bin", "move to recycle bin",
    "move to the recycle bin", "empty trash", "empty the trash", "empty bin", "empty the bin",
    "empty recycle bin", "empty the recycle bin", "clear history", "clear browsing data",
    "clear data", "clear all", "don't save", "dont save", "do not save", "empty deleted items",
    "empty folder", "wipe", "shred", "destroy", "factory reset", "reset this pc", "format disk",
    "format drive", "close account", "close my account", "deactivate account",
    "deactivate my account",
    "löschen", "loeschen", "entfernen", "verwerfen", "deinstallieren", "papierkorb leeren",
    "in den papierkorb", "in papierkorb verschieben", "nicht speichern",
    "supprimer", "supprimez", "effacer", "effacez", "retirer", "désinstaller",
    "vider la corbeille", "mettre à la corbeille", "déplacer vers la corbeille",
    "placer dans la corbeille", "ne pas enregistrer",
    "eliminar", "borrar", "suprimir", "quitar", "descartar", "desinstalar", "vaciar papelera",
    "vaciar la papelera", "mover a la papelera", "mover a papelera", "enviar a la papelera",
    "trasladar a la papelera", "no guardar",
    "apagar", "excluir", "remover", "deletar", "esvaziar lixeira", "esvaziar a lixeira",
    "mover para a lixeira", "mover para lixeira", "esvaziar reciclagem",
    "esvaziar a reciclagem", "mover para a reciclagem", "esvaziar o lixo",
    "mover para o lixo", "não salvar", "não guardar",
    "elimina", "eliminare", "cancella", "cancellare", "rimuovi", "rimuovere", "disinstalla",
    "disinstallare", "svuota cestino", "svuota il cestino", "sposta nel cestino", "non salvare",
    "verwijderen", "verwijder", "weggooien", "deïnstalleren", "prullenbak leegmaken",
    "prullenbak legen", "naar prullenbak", "naar de prullenbak",
    "naar prullenmand", "naar de prullenmand", "prullenmand leegmaken", "niet opslaan",
    "alles wissen", "gegevens wissen", "geschiedenis wissen",
    "हटाएं", "हटाइए", "हटाओ", "हटा दें", "मिटाएं", "मिटाइए", "मिटा दें", "डिलीट",
    "अनइंस्टॉल", "ट्रैश में डालें", "ट्रैश में ले जाएं", "ट्रैश खाली करें",
    "削除", "消去", "破棄", "アンインストール", "ごみ箱を空にする", "ゴミ箱を空にする",
    "ごみ箱に移動", "ゴミ箱に移動", "ごみ箱へ移動", "ゴミ箱へ移動",
    "ごみ箱に入れる", "ゴミ箱に入れる", "保存しない", "初期化",
    "删除", "移除", "抹掉", "丢弃", "卸载", "清空回收站", "清空垃圾桶", "清空废纸篓", "清倒废纸篓",
    "移到回收站", "移至回收站", "移到垃圾桶", "移至垃圾桶", "移到废纸篓", "移至废纸篓",
    "清除历史记录", "清除数据",
    "丢到垃圾桶", "不保存", "格式化", "恢复出厂设置",
    "刪除", "捨棄", "解除安裝", "清空資源回收筒", "移至資源回收筒", "移到資源回收筒",
    "清除歷史記錄", "清除資料",
    "丟到垃圾桶", "不儲存", "恢復原廠設定",
];

/// Something goes to somebody else.
#[rustfmt::skip]
pub(super) const SEND: &[&str] = &[
    "send", "resend", "submit", "reply all",
    "senden", "sende", "absenden", "versenden", "abschicken", "schicken", "verschicken",
    "übermitteln", "uebermitteln", "einreichen",
    "envoyer", "envoyez", "envoie", "renvoyer", "soumettre", "soumettez",
    "enviar", "envía", "envíe", "mandar",
    "submeter",
    "invia", "inviare", "manda", "mandare", "spedisci", "spedire",
    "verzenden", "verzend", "versturen", "verstuur", "stuur", "sturen", "zenden", "inzenden",
    "indienen",
    "भेजें", "भेजिए", "भेजो", "भेज दें", "भेजना", "सेंड", "सबमिट", "जमा करें",
    "送信", "送る", "送付", "提出",
    "发送", "提交", "送出",
    "發送", "傳送",
];

/// Something is shown to others.
#[rustfmt::skip]
pub(super) const PUBLISH: &[&str] = &[
    "publish", "republish", "post", "repost",
    "veröffentlichen", "veroeffentlichen", "publizieren", "posten",
    "publier", "publiez",
    "publicar", "postear",
    "postar",
    "pubblicare", "pubblica ora", "pubblica adesso",
    "publiceren", "publiceer", "plaatsen", "plaats bericht", "plaats reactie",
    "प्रकाशित करें", "पब्लिश", "पोस्ट करें",
    "公開", "投稿", "ポストする",
    "发布", "发表", "发帖",
    "發布", "發佈", "發表", "發文", "發帖",
];

/// Words that mean it only when the name has no other word: with others they
/// are the name of a thing ("Purchase history", "Cartella pubblica"). A price
/// and the words of [`BESIDE`] can stand with them: "Order for $20".
#[rustfmt::skip]
pub(super) const ALONE: &[(super::RiskKind, &str)] = &[
    (super::RiskKind::Pay, "order"), (super::RiskKind::Pay, "purchase"),
    (super::RiskKind::Pay, "compra"),
    (super::RiskKind::Pay, "koop"),
    (super::RiskKind::Pay, "transfer"), (super::RiskKind::Pay, "check out"),
    (super::RiskKind::Pay, "subscribe"), (super::RiskKind::Pay, "abonnieren"),
    (super::RiskKind::Pay, "s'abonner"), (super::RiskKind::Pay, "suscribirse"),
    (super::RiskKind::Pay, "abbonati"), (super::RiskKind::Pay, "abonneren"),
    (super::RiskKind::Pay, "お支払い"),
    (super::RiskKind::Delete, "format"),
    (super::RiskKind::Publish, "share"), (super::RiskKind::Publish, "tweet"),
    (super::RiskKind::Publish, "comment"), (super::RiskKind::Publish, "teilen"),
    (super::RiskKind::Publish, "partager"), (super::RiskKind::Publish, "compartir"),
    (super::RiskKind::Publish, "partilhar"), (super::RiskKind::Publish, "compartilhar"),
    (super::RiskKind::Publish, "condividi"), (super::RiskKind::Publish, "delen"),
    (super::RiskKind::Publish, "शेयर करें"), (super::RiskKind::Publish, "साझा करें"),
    (super::RiskKind::Publish, "共有"), (super::RiskKind::Publish, "共有する"),
    (super::RiskKind::Publish, "シェア"), (super::RiskKind::Publish, "分享"),
    (super::RiskKind::Publish, "pubblica"),
    (super::RiskKind::Publish, "पोस्ट"),
    (super::RiskKind::Publish, "ポスト"),
];

/// What can stand beside a word of [`ALONE`], as well as numbers: the words
/// around a price.
#[rustfmt::skip]
pub(super) const BESIDE: &[&str] = &[
    "for", "für", "pour", "por", "per", "voor", "us", "usd", "eur", "euro", "gbp", "inr", "rs",
    "jpy", "cny", "rmb", "chf", "cad", "aud", "brl", "r",
];

/// Japanese and Chinese words that have one of the others in them and name
/// who did it, when or where it was done, or that it was: "送信者" is
/// "sender", and "已删除" is "deleted". They are taken out of a name before
/// the others are looked for, so another one beside them still counts:
/// "削除済みを削除" is "delete what was deleted". What follows one of these
/// cannot make another word of its last character.
#[rustfmt::skip]
pub(super) const DONE: &[&str] = &[
    "送信者", "送信元", "送信先", "送信済", "送信トレイ", "送信した",
    "送信された", "未送信", "見送る", "送付先", "提出済", "提出者",
    "削除済", "削除した", "削除された",
    "購入済", "購入者", "購入した", "注文済", "注文者",
    "注文した",
    "公開済", "公開された", "非公開", "未公開", "投稿済", "投稿者",
    "投稿された",
    "已发送", "未发送", "发送者", "已提交", "提交者",
    "已删除", "最近删除", "已移除",
    "已支付", "未支付", "待支付", "支付方式", "已付款", "未付款", "待付款",
    "付款方式", "已购买",
    "已发布", "未发布", "发布者", "发布于", "已发表",
    "发表于",
    "已發送", "未發送", "發送者", "已傳送", "傳送者", "已送出",
    "已刪除", "最近刪除",
    "已購買",
    "已發布", "已發佈", "未發布", "未發佈", "發布者", "發佈者",
    "發布於", "發佈於", "已發表", "發表於",
];

/// More of these, that count only at the end of a name or before a sign, a
/// digit or a letter of another script. Their last character can begin the
/// next word: "删除线" is "strikethrough", and "删除线程" is "delete thread".
#[rustfmt::skip]
pub(super) const DONE_AT_END: &[&str] = &[
    "送信日", "送信履歴", "提出日", "購入日", "購入履歴", "注文日", "注文番号", "注文履歴", "注文内容",
    "注文状況", "公開日", "投稿日", "投稿一覧", "发送人", "发送时间", "提交人", "提交时间", "提交记录",
    "删除线", "支付宝", "支付记录", "付款人", "付款记录", "购买记录", "购买历史", "转账记录", "发布人",
    "发布日期", "发布时间", "發送人", "刪除線", "支付寶", "付款紀錄", "付款記錄", "購買紀錄", "購買記錄",
    "轉帳紀錄", "發布日期", "發佈日期", "發布時間", "發佈時間", "送金履歴", "汇款记录", "充值记录", "匯款紀錄",
    "儲值紀錄",
];

/// Names that only agree to what the window asks. What a press does then
/// stands in the title of the window: "OK" under "Delete the file?".
#[rustfmt::skip]
pub(super) const AGREE: &[&str] = &[
    "ok", "okay", "yes", "confirm", "continue", "proceed", "i agree", "agree", "accept",
    "yes to all", "ok to all", "accept all", "confirm all", "continue anyway", "proceed anyway",
    "ja", "bestätigen", "fortfahren", "weiter", "akzeptieren", "ja alle", "ja für alle",
    "oui", "confirmer", "continuer", "valider", "accepter", "j'accepte", "oui pour tout",
    "oui pour tous",
    "sí", "confirmar", "continuar", "aceptar", "sí a todo", "sí a todos",
    "sim", "prosseguir", "aceitar", "sim para todos", "sim para tudo", "sim a todos",
    "conferma", "continua", "procedi", "accetta", "sì a tutti", "sì a tutto",
    "bevestigen", "doorgaan", "akkoord", "ja op alles", "ja op alle", "ja alles",
    "हाँ", "ठीक है", "ओके", "पुष्टि करें", "जारी रखें",
    "はい", "確認", "確定", "続行", "続ける", "実行", "すべてはい", "同意する",
    "是", "好", "好的", "确定", "确认", "继续", "全是", "全部是", "同意",
    "確認", "繼續",
];
