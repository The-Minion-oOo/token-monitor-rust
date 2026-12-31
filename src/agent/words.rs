//! The words of the terminal dashboard. They match those of the app where it has the same ones.

macro_rules! words {
    ($name:ident; $($key:ident => [$($translation:literal),+ $(,)?]),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub(in crate::agent) enum $name {
            $($key),+
        }

        impl $name {
            /// English, Traditional and Simplified Chinese, Korean, Japanese, Portuguese and
            /// Spanish, as in the app's own list.
            const fn translations(self) -> [&'static str; 7] {
                match self {
                    $(Self::$key => [$($translation),+]),+
                }
            }

            pub(in crate::agent) const fn of(
                self,
                language: $crate::language::Language,
            ) -> &'static str {
                self.translations()[language.column()]
            }

            /// With the value for its one gap.
            pub(in crate::agent) fn with(
                self,
                language: $crate::language::Language,
                value: &str,
            ) -> String {
                let text = self.of(language);
                match text.split_once('{') {
                    Some((start, rest)) => {
                        let end = rest.split_once('}').map_or("", |(_, end)| end);
                        format!("{start}{value}{end}")
                    }
                    None => text.to_owned(),
                }
            }

            #[cfg(test)]
            pub(in crate::agent) const ALL: &[Self] = &[$(Self::$key),+];

            /// Every language says something and has the same gap.
            #[cfg(test)]
            pub(in crate::agent) fn check() {
                let gap = |text: &str| {
                    let rest = text.split_once('{')?.1;
                    assert!(!rest.contains('{'), "{text}");
                    rest.split_once('}').map(|(name, _)| name.to_owned())
                };
                for word in Self::ALL {
                    let all = word.translations();
                    for text in all {
                        assert!(!text.is_empty());
                        assert_eq!(gap(text), gap(all[0]), "{word:?}");
                    }
                }
            }
        }
    };
}
pub(super) use words;

words! { Word;
    Agent => ["Agent", "Agent", "Agent", "Agent", "Agent", "Agent", "Agent"],
    Hub => ["Hub", "Hub", "Hub", "Hub", "Hub", "Hub", "Hub"],
    ThisDevice => ["This device", "此裝置", "此设备", "이 기기", "このデバイス", "Este dispositivo", "Este dispositivo"],
    // Where "This device" is too long.
    Local => ["Local", "本機", "本地", "로컬", "ローカル", "Local", "Local"],
    Today => ["Today", "今天", "今天", "오늘", "今日", "Hoje", "Hoy"],
    Month => ["Month", "月", "月", "월", "月", "Mês", "Mes"],
    Total => ["Total", "總計", "总计", "합계", "合計", "Total", "Total"],
    TotalTokens => ["Total tokens", "總 Token", "总 Token", "총 토큰", "総トークン", "Total de tokens", "Tokens totales"],
    Tokens => ["Tokens", "Tokens", "Tokens", "토큰", "トークン", "Tokens", "Tokens"],
    CountTokens => ["{count} tokens", "{count} tokens", "{count} tokens", "{count} 토큰", "{count} トークン", "{count} tokens", "{count} tokens"],
    Cost => ["Cost", "成本", "成本", "비용", "コスト", "Custo", "Coste"],
    Messages => ["Messages", "訊息數", "消息数", "메시지", "メッセージ数", "Mensagens", "Mensajes"],
    ActiveTime => ["Active", "活躍", "活跃", "활동", "アクティブ", "Ativo", "Activo"],
    AiTools => ["AI tools", "AI 工具", "AI 工具", "AI 도구", "AI ツール", "Ferramentas de IA", "Herramientas de IA"],
    Models => ["Models", "模型", "模型", "모델", "モデル", "Modelos", "Modelos"],
    TopModel => ["Top model", "最常用模型", "最常用模型", "가장 많이 쓴 모델", "最も使ったモデル", "Modelo principal", "Modelo principal"],
    TopCount => ["Top {count}", "前 {count} 名", "前 {count} 名", "상위 {count}개", "上位 {count}", "Top {count}", "Top {count}"],
    Share => ["Share", "佔比", "占比", "비율", "割合", "Parcela", "Cuota"],
    Sessions => ["Sessions", "會話", "会话", "세션", "セッション", "Sessões", "Sesiones"],
    Latest => ["Latest", "最近", "最近", "최근", "最新", "Recentes", "Últimas"],
    OneCall => ["1 call", "1 次呼叫", "1 次调用", "호출 1회", "呼び出し 1 回", "1 chamada", "1 llamada"],
    CountCalls => ["{count} calls", "{count} 次呼叫", "{count} 次调用", "호출 {count}회", "呼び出し {count} 回", "{count} chamadas", "{count} llamadas"],
    CacheShare => ["{count} cache", "快取 {count}", "缓存 {count}", "캐시 {count}", "キャッシュ {count}", "{count} cache", "{count} caché"],
    Input => ["Input", "輸入", "输入", "입력", "入力", "Entrada", "Entrada"],
    CacheRead => ["Cache read", "快取讀取", "缓存读取", "캐시 읽기", "キャッシュ読み取り", "Leitura do cache", "Lectura de caché"],
    CacheWrite => ["Cache write", "快取寫入", "缓存写入", "캐시 쓰기", "キャッシュ書き込み", "Gravação em cache", "Escritura en caché"],
    Output => ["Output", "輸出", "输出", "출력", "出力", "Saída", "Salida"],
    // The same three where there is little room.
    Read => ["Read", "讀取", "读取", "읽기", "読み込み", "Leitura", "Lectura"],
    Write => ["Write", "寫入", "写入", "쓰기", "書き込み", "Gravação", "Escritura"],
    Unknown => ["Unknown", "未知", "未知", "알 수 없음", "不明", "Desconhecido", "Desconocido"],
    Other => ["Other", "其他", "其他", "기타", "その他", "Outros", "Otros"],
    CacheHit => ["Cache hit", "快取命中率", "缓存命中率", "캐시 적중률", "キャッシュ率", "Taxa de cache", "Acierto de caché"],
    Unclassified => ["Unclassified", "未分類", "未分类", "미분류", "未分類", "Sem classificação", "Sin clasificar"],
    Last30Days => ["Last 30 days", "最近 30 日", "最近 30 天", "최근 30일", "過去 30 日", "Últimos 30 dias", "Últimos 30 días"],
    Last12Months => ["Last 12 months", "近 12 個月", "近 12 个月", "최근 12개월", "過去12ヶ月", "Últimos 12 meses", "Últimos 12 meses"],
    ThisMonth => ["This month", "本月", "本月", "이번 달", "今月", "Este mês", "Este mes"],
    AverageDay => ["Avg {count}/day", "平均 {count}/天", "平均 {count}/天", "평균 {count}/일", "平均 {count}/日", "Média {count}/dia", "Media {count}/día"],
    AverageMonth => ["Avg {count}/mo", "平均 {count}/月", "平均 {count}/月", "평균 {count}/월", "平均 {count}/月", "Média {count}/mês", "Media {count}/mes"],
    Peak => ["Peak {count}", "峰值 {count}", "峰值 {count}", "최고 {count}", "ピーク {count}", "Pico {count}", "Máximo {count}"],
    Limits => ["Limits", "額度", "额度", "할당량", "使用枠", "Cotas", "Cuotas"],
    Remaining => ["Remaining", "剩餘", "剩余", "남은 양", "残量", "Restante", "Restante"],
    CountMore => ["+{count} more", "還有 {count} 項", "还有 {count} 项", "외 {count}개", "ほか {count} 件", "+{count} mais", "+{count} más"],
    Activity => ["Activity", "活動", "活动", "활동", "アクティビティ", "Atividade", "Actividad"],
    Scanning => ["Scanning", "掃描中", "扫描中", "스캔 중", "スキャン中", "Verificando", "Escaneando"],
    // While another program sends the usage of this computer.
    Waiting => ["Waiting", "等待中", "等待中", "대기 중", "待機中", "Aguardando", "En espera"],
    SentElsewhere => ["Another program sends this usage", "另一個程式正在傳送此用量", "另一个程序正在发送此用量", "다른 프로그램이 이 사용량을 보내는 중", "別のプログラムがこの使用量を送信中", "Outro programa envia este uso", "Otro programa envía este uso"],
    Syncing => ["Syncing", "同步中", "同步中", "동기화 중", "同期中", "Sincronizando", "Sincronizando"],
    Synced => ["Synced", "已同步", "已同步", "동기화됨", "同期済み", "Sincronizado", "Sincronizado"],
    LastTime => ["last {time}", "上次 {time}", "上次 {time}", "마지막 {time}", "前回 {time}", "último {time}", "último {time}"],
    ScanFailed => ["Scan failed", "掃描失敗", "扫描失败", "스캔 실패", "スキャンに失敗しました", "Falha na verificação", "Ha fallado el escaneo"],
    SyncFailed => ["Sync failed", "同步失敗", "同步失败", "동기화 실패", "同期に失敗しました", "Falha na sincronização", "Ha fallado la sincronización"],
    RunForDetails => ["Use token-monitor-agent run for details", "詳情請執行 token-monitor-agent run", "详情请运行 token-monitor-agent run", "자세한 내용은 token-monitor-agent run으로 확인하세요", "詳細は token-monitor-agent run で確認できます", "Use token-monitor-agent run para ver detalhes", "Usa token-monitor-agent run para ver los detalles"],
    ReadingUsage => ["Reading local usage…", "正在讀取本機用量…", "正在读取本机用量…", "로컬 사용량을 읽는 중…", "ローカルの使用量を読み取り中…", "Lendo o uso local…", "Leyendo el uso local…"],
    NoUsage => ["No tool usage in this period", "此期間尚無工具使用", "此期间暂无工具使用", "이 기간에 도구 사용량이 없습니다", "この期間のツール使用量はありません", "Nenhum uso de ferramentas neste período", "No hay uso de herramientas en este periodo"],
    StartingScan => ["Starting local scan", "開始掃描本機", "开始扫描本机", "로컬 스캔 시작", "ローカルのスキャンを開始します", "Iniciando a verificação local", "Iniciando el escaneo local"],
    UsageUpdated => ["Local usage updated", "本機用量已更新", "本机用量已更新", "로컬 사용량 업데이트됨", "ローカルの使用量を更新しました", "Uso local atualizado", "Uso local actualizado"],
    RecordsLeftOut => ["Unreadable records not counted: {tools}", "無法讀取而未計入的記錄：{tools}", "无法读取而未计入的记录：{tools}", "읽을 수 없어 집계하지 않은 기록: {tools}", "読み取れず集計していない記録: {tools}", "Registros ilegíveis não contados: {tools}", "Registros ilegibles no contados: {tools}"],
    TotalsRevised => ["Local totals revised", "已修正本機總量", "已修正本机总量", "로컬 합계 수정됨", "ローカルの合計を修正しました", "Totais locais corrigidos", "Totales locales corregidos"],
    SyncedToHub => ["Sent to the Hub", "已傳送到 Hub", "已发送到 Hub", "Hub로 전송됨", "Hub に送信しました", "Enviado ao Hub", "Enviado al Hub"],
    HubStarted => ["Hub started", "Hub 已啟動", "Hub 已启动", "Hub 시작됨", "Hub を開始しました", "Hub iniciado", "Hub iniciado"],
    ListeningOn => ["Listening on {address}", "正在監聽 {address}", "正在监听 {address}", "{address}에서 수신 중", "{address} で待機中", "Escutando em {address}", "Escuchando en {address}"],
    AllDevices => ["All devices", "所有裝置", "所有设备", "모든 기기", "すべてのデバイス", "Todos os dispositivos", "Todos los dispositivos"],
    OneDevice => ["1 device", "1 部裝置", "1 台设备", "기기 1대", "1台のデバイス", "1 dispositivo", "1 dispositivo"],
    CountDevices => ["{count} devices", "{count} 部裝置", "{count} 台设备", "기기 {count}대", "{count}台のデバイス", "{count} dispositivos", "{count} dispositivos"],
    Devices => ["Devices", "裝置", "设备", "기기", "デバイス", "Dispositivos", "Dispositivos"],
    Device => ["Device", "裝置", "设备", "기기", "デバイス", "Dispositivo", "Dispositivo"],
    System => ["System", "系統", "系统", "시스템", "システム", "Sistema", "Sistema"],
    LastSync => ["Last sync", "上次同步", "上次同步", "마지막 동기화", "最終同期", "Última sinc.", "Última sinc."],
    Live => ["Live", "即時", "实时", "실시간", "ライブ", "Ao vivo", "En vivo"],
    Idle => ["Idle", "閒置", "空闲", "대기", "待機", "Ocioso", "Inactivo"],
    Offline => ["Offline", "離線", "离线", "오프라인", "オフライン", "Offline", "Sin conexión"],
    Now => ["just now", "剛剛", "刚刚", "방금", "たった今", "agora mesmo", "Ahora mismo"],
    MinutesAgo => ["{count}m ago", "{count} 分鐘前", "{count} 分钟前", "{count}분 전", "{count}分前", "há {count}min", "Hace {count} min"],
    HoursAgo => ["{count}h ago", "{count} 小時前", "{count} 小时前", "{count}시간 전", "{count}時間前", "há {count}h", "Hace {count} h"],
    DaysAgo => ["{count}d ago", "{count} 天前", "{count} 天前", "{count}일 전", "{count}日前", "há {count}d", "Hace {count} d"],
    Joined => ["{name} joined", "{name} 已加入", "{name} 已加入", "{name} 참여함", "{name} が参加しました", "{name} entrou", "{name} se ha unido"],
    Back => ["{name} is back", "{name} 已恢復", "{name} 已恢复", "{name} 다시 연결됨", "{name} が復帰しました", "{name} voltou", "{name} ha vuelto"],
    Quiet => ["{name} went quiet", "{name} 沒有新資料", "{name} 没有新数据", "{name} 응답 없음", "{name} からの更新が止まりました", "{name} parou de enviar", "{name} ha dejado de enviar"],
    WaitingForDevice => ["Waiting for the first device…", "正在等待第一台裝置…", "正在等待第一台设备…", "첫 번째 기기를 기다리는 중…", "最初のデバイスを待っています…", "Aguardando o primeiro dispositivo…", "Esperando el primer dispositivo…"],
    PointDevice => ["Connect a device to {address} with the secret of this Hub", "使用此 Hub 的密鑰將裝置連線到 {address}", "使用此 Hub 的密钥将设备连接到 {address}", "이 Hub의 시크릿으로 기기를 {address}에 연결하세요", "この Hub のシークレットでデバイスを {address} に接続してください", "Conecte um dispositivo a {address} com o segredo deste Hub", "Conecta un dispositivo a {address} con el secreto de este Hub"],
    SecretRequired => ["Secret required", "需要密鑰", "需要密钥", "시크릿 필요", "シークレットが必要", "Exige segredo", "Requiere secreto"],
    Quit => ["quit", "離開", "退出", "종료", "終了", "sair", "salir"],
    Period => ["period", "期間", "期间", "기간", "期間", "período", "periodo"],
    Chart => ["chart", "圖表", "图表", "차트", "グラフ", "gráfico", "gráfico"],
    Frame => ["frame", "邊框", "边框", "테두리", "枠", "moldura", "marco"],
    Select => ["device", "裝置", "设备", "기기", "デバイス", "dispositivo", "dispositivo"],
    Resize => ["Resize to {size}", "請放大到 {size}", "请放大到 {size}", "{size}(으)로 키우세요", "{size} に広げてください", "Aumente para {size}", "Amplía a {size}"],
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Language;

    #[test]
    fn every_language_keeps_the_gap_and_says_what_the_app_says() {
        Word::check();
        assert_eq!(
            Word::Joined.with(Language::Japanese, "生成"),
            "生成 が参加しました"
        );
        assert_eq!(Word::Today.with(Language::System, "x"), "Today");
        #[cfg(windows)]
        {
            let mut same = 0;
            for word in Word::ALL {
                let all = word.translations();
                let app = Language::CHOICES[1..]
                    .iter()
                    .map(|language| language.phrase(all[0]));
                let app: Vec<_> = app.collect();
                // The app writes two of them in several ways. The others are the same.
                if app[1] != app[0]
                    && !matches!(
                        word,
                        Word::Today
                            | Word::Month
                            | Word::Total
                            | Word::ThisDevice
                            | Word::ActiveTime
                            | Word::TopModel
                            | Word::Live
                            | Word::Idle
                    )
                {
                    assert_eq!(app, all, "{word:?}");
                    same += 1;
                }
            }
            assert!(same >= 20, "{same}");
        }
    }
}
