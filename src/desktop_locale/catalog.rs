// English, Traditional Chinese, Simplified Chinese, Korean, Japanese, Portuguese, Spanish.
macro_rules! catalog {
    ($($key:ident => [$($translation:literal),+]),+ $(,)?) => {
        #[derive(Clone, Copy)]
        // Some platforms do not expose all of the workspace controls.
        #[allow(dead_code)]
        pub(crate) enum Text {
            $($key),+
        }

        impl Text {
            pub(super) const fn translations(self) -> [&'static str; 7] {
                match self {
                    $(Self::$key => [$($translation),+]),+
                }
            }
        }

        #[cfg(test)]
        pub(super) const ALL_TEXT: &[Text] = &[$(Text::$key),+];
    };
}

catalog! {
    Home => ["Home", "首頁", "首页", "홈", "ホーム", "Início", "Inicio"],
    Dashboard => ["Dashboard", "儀表板", "仪表板", "대시보드", "ダッシュボード", "Painel", "Panel"],
    Sessions => ["Sessions", "工作階段", "会话", "세션", "セッション", "Sessões", "Sesiones"],
    Settings => ["Settings", "設定", "设置", "설정", "設定", "Configurações", "Ajustes"],
    CloseSettings => ["Close Settings", "關閉設定", "关闭设置", "설정 닫기", "設定を閉じる", "Fechar configurações", "Cerrar ajustes"],
    General => ["General", "一般", "常规", "일반", "一般", "Geral", "General"],
    Appearance => ["Appearance", "外觀", "外观", "모양", "外観", "Aparência", "Apariencia"],
    Language => ["Language", "語言", "语言", "언어", "言語", "Idioma", "Idioma"],
    System => ["System language", "系統語言", "系统语言", "시스템 언어", "システム言語", "Idioma do sistema", "Idioma del sistema"],
    Theme => ["Theme", "主題", "主题", "테마", "テーマ", "Tema", "Tema"],
    ThemeSystem => ["System", "跟隨系統", "跟随系统", "시스템 설정", "システム設定", "Sistema", "Sistema"],
    Light => ["Light", "淺色", "浅色", "밝게", "ライト", "Claro", "Claro"],
    Dark => ["Dark", "深色", "深色", "어둡게", "ダーク", "Escuro", "Oscuro"],
    Window => ["Window", "視窗", "窗口", "창", "ウィンドウ", "Janela", "Ventana"],
    Main => ["Main", "主要", "主要", "메인", "メイン", "Principal", "Principal"],
    Collection => ["Collection", "收集", "采集", "수집", "収集", "Coleta", "Recopilación"],
    Sync => ["Multi-device Sync", "多裝置同步", "多设备同步", "기기 간 동기화", "デバイス間の同期", "Sincronização entre dispositivos", "Sincronización entre dispositivos"],
    Limits => ["Limits", "用量上限", "用量上限", "한도", "利用上限", "Limites", "Límites"],
    DashboardLimitsHighlight => ["Highlight low limits", "標示即將用盡的額度", "标出即将用尽的额度", "남은 한도가 적을 때 강조", "残りが少ない上限を強調", "Destacar limites baixos", "Resaltar límites bajos"],
    DashboardLimitProviderOrder => ["Limit provider order", "額度供應商順序", "额度提供商顺序", "한도 공급자 순서", "利用上限のプロバイダー順", "Ordem dos provedores de limites", "Orden de proveedores de límites"],
    DashboardLimitAutomaticOrder => ["Use automatic order", "使用自動排序", "使用自动排序", "자동 정렬 사용", "自動並べ替えを使う", "Usar ordem automática", "Usar orden automático"],
    DashboardLimitsRemaining => ["Remaining", "剩餘", "剩余", "남은 양", "残り", "Restante", "Restante"],
    DashboardLimitsEmpty => ["No live limit windows yet", "尚無即時額度", "暂无实时额度", "아직 실시간 한도가 없음", "利用上限のライブデータはありません", "Sem dados de limites em tempo real", "Sin datos de límites en tiempo real"],
    CodexLimits => ["Codex limits", "Codex 用量上限", "Codex 用量上限", "Codex 한도", "Codex の利用上限", "Limites do Codex", "Límites de Codex"],
    ClaudeLimits => ["Claude Code limits", "Claude Code 用量上限", "Claude Code 用量上限", "Claude Code 한도", "Claude Code の利用上限", "Limites do Claude Code", "Límites de Claude Code"],
    Tools => ["Tools", "工具", "工具", "도구", "ツール", "Ferramentas", "Herramientas"],
    Models => ["Models", "模型", "模型", "모델", "モデル", "Modelos", "Modelos"],
    SearchModels => ["Search models", "搜尋模型", "搜索模型", "모델 검색", "モデルを検索", "Buscar modelos", "Buscar modelos"],
    MostModelTokens => ["Most tokens", "最多權杖", "最多令牌", "토큰 많은 순", "トークンの多い順", "Mais tokens", "Más tokens"],
    HighestModelCost => ["Highest cost", "費用最高", "费用最高", "비용 높은 순", "費用の高い順", "Maior custo", "Mayor costo"],
    ChangeModelRanking => ["Change model ranking", "切換模型排序", "切换模型排序", "모델 정렬 변경", "モデルの並べ替えを変更", "Alterar ordem dos modelos", "Cambiar orden de modelos"],
    NoModelsInRange => ["No model usage in this date range.", "此日期範圍沒有模型用量。", "此日期范围没有模型用量。", "이 기간에 모델 사용량이 없습니다.", "この期間にモデルの使用量はありません。", "Sem uso de modelos neste período.", "No hay uso de modelos en este intervalo."],
    NoMatchingModels => ["No matching models.", "沒有相符的模型。", "没有匹配的模型。", "일치하는 모델이 없습니다.", "一致するモデルがありません。", "Nenhum modelo encontrado.", "No se encontraron modelos."],
    ToolQuotas => ["Tool quotas", "工具配額", "工具配额", "도구 할당량", "ツールの割り当て", "Cotas das ferramentas", "Cuotas de las herramientas"],
    Status => ["Status", "狀態", "状态", "상태", "ステータス", "Status", "Estado"],
    Plugins => ["Plugins", "外掛", "插件", "플러그인", "プラグイン", "Plugins", "Complementos"],
    Subscriptions => ["Subscriptions", "訂閱", "订阅", "구독", "サブスクリプション", "Assinaturas", "Suscripciones"],
    TopUps => ["Top-ups", "儲值", "充值", "충전", "チャージ", "Recargas", "Recargas"],
    Refresh => ["Refresh", "重新整理", "刷新", "새로 고침", "更新", "Atualizar", "Actualizar"],
    DashboardRangeButtons => ["Usage range buttons", "統計範圍按鈕", "统计范围按钮", "통계 범위 버튼", "集計範囲ボタン", "Botões de intervalo de uso", "Botones de periodo de uso"],
    DashboardRangeToday => ["DAY", "今日", "今日", "오늘", "今日", "HOJE", "HOY"],
    DashboardRangeYesterday => ["YDAY", "昨日", "昨日", "어제", "昨日", "ONTEM", "AYER"],
    DashboardRangeWeek => ["WEEK", "本週", "本周", "이번 주", "今週", "SEM", "SEM"],
    DashboardRangeLast7 => ["7D", "7天", "7天", "7일", "7日", "7D", "7D"],
    DashboardRangeLast30 => ["30D", "30天", "30天", "30일", "30日", "30D", "30D"],
    DashboardRangeMonth => ["MONTH", "本月", "本月", "이번 달", "今月", "MÊS", "MES"],
    DashboardRangeAllTime => ["TOTAL", "總計", "总计", "전체", "全期間", "TUDO", "TODO"],
    DashboardFollowMain => ["Follow main app", "跟隨主應用程式", "跟随主应用", "기본 앱 따르기", "メインアプリに合わせる", "Seguir o aplicativo principal", "Seguir la aplicación principal"],
    DashboardLiveVelocity => ["Live Velocity", "即時速度", "实时速率", "실시간 속도", "ライブ速度", "Velocidade ao vivo", "Velocidad en vivo"],
    RibbonGrouping => ["Usage bar grouping", "用量條分段", "用量条分段", "사용량 막대 분류", "使用量バーの分類", "Agrupamento da barra de uso", "Agrupación de la barra de uso"],
    RibbonTools => ["AI tools", "AI 工具", "AI 工具", "AI 도구", "AI ツール", "Ferramentas de IA", "Herramientas de IA"],
    RibbonTokens => ["Token types", "Token 類型", "Token 类型", "토큰 유형", "トークンの種類", "Tipos de tokens", "Tipos de tokens"],
    RibbonAnatomy => ["Token anatomy", "Token 構成", "Token 构成", "토큰 구성", "トークン構成", "Anatomia de tokens", "Anatomía de tokens"],
    RibbonCacheHit => ["Cache hit", "快取命中率", "缓存命中率", "캐시 적중률", "キャッシュ率", "Taxa de cache", "Acierto de caché"],
    RibbonInput => ["Input", "輸入", "输入", "입력", "入力", "Entrada", "Entrada"],
    RibbonCacheRead => ["Cache read", "快取讀取", "缓存读取", "캐시 읽기", "キャッシュ読み取り", "Leitura do cache", "Lectura de caché"],
    RibbonCacheWrite => ["Cache write", "快取寫入", "缓存写入", "캐시 쓰기", "キャッシュ書込", "Escrita em cache", "Escritura de caché"],
    RibbonOutput => ["Output", "輸出", "输出", "출력", "出力", "Saída", "Salida"],
    RibbonUnclassified => ["Unclassified", "未分類", "未分类", "미분류", "未分類", "Sem classificação", "Sin clasificar"],
    DashboardActiveCount => ["{count} active", "{count} 個執行中", "{count} 个运行中", "{count}개 활성", "{count} 件稼働中", "{count} ativos", "{count} activos"],
    DashboardSettingsSaveFailed => ["Could not save Dashboard settings. Try again.", "無法儲存儀表板設定。請再試一次。", "无法保存仪表板设置。请重试。", "대시보드 설정을 저장할 수 없습니다. 다시 시도해 주세요.", "ダッシュボード設定を保存できませんでした。もう一度お試しください。", "Não foi possível salvar as configurações do painel. Tente novamente.", "No se pudieron guardar los ajustes del panel. Inténtalo de nuevo."],
    OpenAppSettings => ["Open app settings", "開啟應用程式設定", "打开应用设置", "앱 설정 열기", "アプリ設定を開く", "Abrir configurações do aplicativo", "Abrir ajustes de la aplicación"],
    RefreshUsage => ["Refresh usage", "重新整理用量", "刷新用量", "사용량 새로 고침", "使用量を更新", "Atualizar uso", "Actualizar uso"],
    Today => ["Today", "今天", "今天", "오늘", "今日", "Hoje", "Hoy"],
    Yesterday => ["Yesterday", "昨天", "昨天", "어제", "昨日", "Ontem", "Ayer"],
    ThisWeek => ["This Week", "本週", "本周", "이번 주", "今週", "Esta semana", "Esta semana"],
    Last7Days => ["Last 7 Days", "最近 7 天", "最近 7 天", "지난 7일", "過去 7 日間", "Últimos 7 dias", "Últimos 7 días"],
    ThisMonth => ["This Month", "本月", "本月", "이번 달", "今月", "Este mês", "Este mes"],
    Last30Days => ["Last 30 Days", "最近 30 天", "最近 30 天", "지난 30일", "過去 30 日間", "Últimos 30 dias", "Últimos 30 días"],
    AllTime => ["All Time", "所有時間", "所有时间", "전체 기간", "全期間", "Todo o período", "Todo el período"],
    Day => ["Day", "日", "日", "일", "日", "Dia", "Día"],
    Month => ["Month", "月", "月", "월", "月", "Mês", "Mes"],
    Total => ["Total", "總計", "总计", "합계", "合計", "Total", "Total"],
    TotalTokens => ["TOTAL TOKENS", "權杖總數", "令牌总数", "총 토큰 수", "合計トークン数", "TOTAL DE TOKENS", "TOTAL DE TOKENS"],
    Tokens => ["tokens", "權杖", "令牌", "토큰", "トークン", "tokens", "tokens"],
    RangeTotal => ["total tokens", "總權杖", "总令牌", "총 토큰", "合計トークン", "tokens no total", "tokens en total"],
    PeakUsage => ["Peak daily usage", "單日最高用量", "单日最高用量", "일일 최대 사용량", "1 日の最大使用量", "Pico de uso diário", "Pico de uso diario"],
    UnpricedTokens => ["unpriced tokens", "未定價的權杖", "未定价的令牌", "가격 미정 토큰", "未価格のトークン", "tokens sem preço", "tokens sin precio"],
    DateRange => ["Date range", "日期範圍", "日期范围", "날짜 범위", "日付範囲", "Período", "Intervalo de fechas"],
    MoreDateRanges => ["More date ranges", "更多日期範圍", "更多日期范围", "더 많은 날짜 범위", "その他の日付範囲", "Mais períodos", "Más intervalos de fechas"],
    EstimatedCost => ["Estimated cost", "估計費用", "估算费用", "예상 비용", "推定費用", "Custo estimado", "Coste estimado"],
    NoPricing => ["No pricing available", "無定價資料", "无定价信息", "가격 정보 없음", "価格情報なし", "Preço indisponível", "Precio no disponible"],
    LessThan => ["Less than {amount}", "少於 {amount}", "少于 {amount}", "{amount} 미만", "{amount} 未満", "Menos de {amount}", "Menos de {amount}"],
    DailyTokens => ["Daily tokens", "每日權杖", "每日令牌", "일별 토큰", "日別トークン", "Tokens por dia", "Tokens por día"],
    UsageUnavailable => ["Usage unavailable", "用量無法取得", "用量不可用", "사용량을 확인할 수 없음", "使用量を取得できません", "Uso indisponível", "Uso no disponible"],
    CostUnavailable => ["Cost unavailable", "費用無法取得", "费用不可用", "비용을 확인할 수 없음", "費用を取得できません", "Custo indisponível", "Coste no disponible"],
    CollectingUsage => ["Collecting usage…", "正在收集用量…", "正在采集用量…", "사용량 수집 중…", "使用量を収集中…", "Coletando dados de uso…", "Recopilando datos de uso…"],
    StartAtLogin => ["Start at Login", "登入時啟動", "登录时启动", "로그인 시 시작", "ログイン時に起動", "Iniciar ao entrar", "Iniciar al iniciar sesión"],
    HideToTray => ["Hide to tray", "隱藏至系統匣", "隐藏到系统托盘", "트레이로 숨기기", "トレイに隠す", "Ocultar na bandeja", "Ocultar en la bandeja"],
    Overview => ["Overview", "總覽", "概览", "개요", "概要", "Visão geral", "Resumen"],
    OpenDashboardWindow => ["Open Dashboard window", "儀表板視窗", "仪表板窗口", "대시보드 창", "ダッシュボードウィンドウ", "Abrir janela do painel", "Abrir ventana del panel"],
    Trends => ["Trends", "趨勢", "趋势", "추세", "傾向", "Tendências", "Tendencias"],
    Activity => ["Activity", "活動", "活动", "활동", "アクティビティ", "Atividade", "Actividad"],
    Projects => ["Projects", "專案", "项目", "프로젝트", "プロジェクト", "Projetos", "Proyectos"],
}
