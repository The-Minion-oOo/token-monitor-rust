//! The words of the Model Intelligence page, in the order of the shared catalog. Some of them
//! differ from the same English words elsewhere in the app.

use crate::desktop_locale::Language;

macro_rules! words {
    ($($name:ident => $row:expr,)*) => {
        pub(super) struct Words {
            $(pub(super) $name: &'static str,)*
        }

        pub(super) fn words(language: Language) -> Words {
            let column = language.column();
            Words {
                $($name: {
                    const ROW: [&str; 7] = $row;
                    ROW[column]
                },)*
            }
        }

        #[cfg(test)]
        const ROWS: &[[&str; 7]] = &[$($row),*];
    };
}

words! {
    title => ["Price & performance", "價格與表現", "价格与表现", "가격과 성능", "価格と性能", "Preço e desempenho", "Precio y rendimiento"],
    models => ["Models", "模型", "模型", "모델", "モデル", "Modelos", "Modelos"],
    frontier => ["Frontier", "性價比前沿", "性价比前沿", "효율 경계", "効率フロンティア", "Fronteira", "Frontera eficiente"],
    input => ["Input", "輸入", "输入", "입력", "入力", "Entrada", "Entrada"],
    output => ["Output", "輸出", "输出", "출력", "出力", "Saída", "Salida"],
    price => ["Blended price", "混合價", "混合价", "혼합 가격", "加重価格", "Preço misto", "Precio mixto"],
    score => ["Score", "評分", "评分", "점수", "スコア", "Nota", "Puntuación"],
    rank => ["Rank", "排名", "排名", "순위", "順位", "Posição", "Posición"],
    search => ["Search models", "搜尋模型", "搜索模型", "모델 검색", "モデルを検索", "Buscar modelo", "Buscar modelos"],
    providers => ["All providers", "所有供應商", "所有供应商", "모든 제공업체", "全プロバイダー", "Todos os provedores", "Todos los proveedores"],
    efficient => ["Frontier only", "只看前沿", "只看前沿", "경계만 보기", "フロンティアのみ", "Só fronteira", "Solo la frontera"],
    compare => ["Compare", "比較", "比较", "비교", "比較", "Comparar", "Comparar"],
    empty => ["No matching models", "沒有符合條件的模型", "没有符合条件的模型", "일치하는 모델 없음", "該当モデルなし", "Nenhum modelo encontrado", "No hay resultados"],
    reset => ["Reset", "重設", "重置", "초기화", "リセット", "Redefinir", "Restablecer"],
    sources => ["Sources & method", "來源與計算方式", "来源与计算方式", "출처 및 계산 방법", "出典と計算方法", "Fontes e método", "Fuentes y método"],
    method => ["Highest score per model. Base USD rates per million tokens using a 3:1 input/output blend, excluding caching and long-context tiers. Each point on the frontier improves on every cheaper option.", "每個模型取最高分。按 3:1 輸入/輸出比例計算每百萬 tokens 的美元基本價，不含快取及長上下文費率。前沿上的每款模型都比更便宜的選項得分高。", "每个模型取最高分。按 3:1 输入/输出比例计算每百万 tokens 的美元基础价，不含缓存及长上下文费率。前沿上的每款模型都比更便宜的选项得分高。", "모델별 최고 점수입니다. 입력 3:출력 1 비율에 따른 백만 토큰당 기본 달러 가격이며 캐시 및 긴 문맥 요금은 제외합니다. 경계에 있는 각 모델은 더 저렴한 모든 옵션보다 점수가 높습니다.", "各モデルの最高点。入力3:出力1の比率に基づく百万トークン当たりの基本ドル料金で、キャッシュと長文料金は除外。フロンティア上の各モデルは、より安価な全モデルより高得点です。", "Melhor nota de cada modelo. Preço base em USD por milhão de tokens na proporção 3:1 de entrada/saída, sem cache ou contexto longo. Cada modelo na fronteira supera todos os mais baratos.", "Mejor puntuación de cada modelo. Tarifas base en USD por millón de tokens con mezcla 3:1 de entrada/salida, sin caché ni tarifas de contexto largo. Cada modelo de la frontera supera a todos los más baratos."],
    top => ["Top scored", "最高分", "最高分", "최고점", "最高点", "Maior nota", "Mejor puntuación"],
    selected => ["Selected", "已選模型", "已选模型", "선택한 모델", "選択中", "Seleção", "Selección"],
    rates => ["Pricing", "價格", "价格", "가격", "料金", "Preço", "Tarifas"],
    source => ["Source", "來源", "来源", "출처", "出典", "Fonte", "Fuente"],
    model => ["Model", "模型", "模型", "모델", "モデル", "Modelo", "Modelo"],
    versus => ["Compare with", "比較對象", "比较对象", "비교 대상", "比較対象", "Comparar com", "Comparar con"],
    axis => ["USD per million tokens · log scale", "美元 / 百萬 tokens · 對數軸", "美元 / 百万 tokens · 对数轴", "백만 토큰당 USD · 로그 축", "米ドル / 百万トークン · 対数軸", "USD por milhão de tokens · escala log", "USD por millón de tokens · escala logarítmica"],
    elo => ["Highest UI Elo across variants", "各版本中最高的 UI Elo", "各版本中最高的 UI Elo", "변형 중 최고 UI Elo", "全構成の最高 UI Elo", "Maior Elo de UI entre variantes", "Mejor Elo de UI entre variantes"],
    checking => ["Checking…", "檢查中…", "检查中…", "확인 중…", "確認中…", "Verificando…", "Comprobando…"],
    checked => ["Last checked", "上次檢查", "上次检查", "마지막 확인", "最終確認", "Última verificação", "Última consulta"],
    offline => ["Update unavailable · showing saved data", "暫時無法更新，沿用現有資料", "暂时无法更新，沿用现有数据", "업데이트 불가 · 저장된 데이터 표시", "更新できないため保存済みデータを表示", "Falha na atualização · dados salvos", "No se pudo actualizar · datos guardados"],
    built_in => ["Built-in data", "內置資料", "内置数据", "기본 데이터", "内蔵データ", "Dados incluídos", "Datos incluidos"],
    published => ["Published", "發布時間", "发布时间", "게시 일시", "公開日時", "Publicado", "Publicado"],
    intelligence => ["Intelligence", "綜合能力", "综合能力", "종합 역량", "総合力", "Inteligência", "Inteligencia"],
    engineering => ["Engineering", "工程能力", "工程能力", "엔지니어링", "技術力", "Engenharia", "Ingeniería"],
    ui => ["UI Design", "介面設計", "界面设计", "UI 디자인", "UI デザイン", "Design de UI", "Diseño de UI"],
    index => ["AA Intelligence Index", "AA 綜合能力指數", "AA 综合能力指数", "AA 종합 역량 지수", "AA 総合能力指数", "Índice de inteligência da AA", "Índice de inteligencia de AA"],
    engineering_index => ["AA Engineering Index", "AA 工程能力指數", "AA 工程能力指数", "AA 엔지니어링 지수", "AA エンジニアリング指数", "Índice de engenharia da AA", "Índice de ingeniería de AA"],
    design_index => ["Design Arena · UI Components Elo", "Design Arena · 介面元件 Elo", "Design Arena · 界面组件 Elo", "Design Arena · UI 구성 요소 Elo", "Design Arena · UI コンポーネント Elo", "Design Arena · Elo de componentes de UI", "Design Arena · Elo de componentes de UI"],
    swap => ["Swap models", "交換比較模型", "交换比较模型", "비교 모델 바꾸기", "比較モデルを入れ替え", "Trocar modelos", "Intercambiar modelos"],
    relative => ["A relative to B", "A 相對於 B", "A 相对于 B", "B 대비 A", "B と比較した A", "A em relação a B", "A frente a B"],
    via => ["via", "經由", "经由", "제공처", "提供元", "via", "a través de"],
    license => ["Filtered, matched and ranked under CC BY 4.0", "依 CC BY 4.0 授權篩選、配對及排名", "按 CC BY 4.0 许可筛选、匹配并排名", "CC BY 4.0에 따라 필터링, 매칭 및 순위 산정", "CC BY 4.0 に基づき抽出、照合、順位付け", "Dados filtrados, combinados e classificados sob CC BY 4.0", "Datos filtrados, combinados y clasificados según CC BY 4.0"],
    unit => ["Price per 1M tokens", "每百萬 Tokens 價格", "每百万 Tokens 价格", "토큰 100만 개당 가격", "100万トークンあたりの料金", "Preço por milhão de tokens", "Precio por millón de tokens"],
    ranking => ["Model rankings", "模型排名", "模型排名", "모델 순위", "モデルランキング", "Ranking de modelos", "Clasificación de modelos"],
    heatmap => ["Heatmap", "熱圖", "热力图", "히트맵", "ヒートマップ", "Mapa de calor", "Mapa de calor"],
    set_b => ["Set as B", "設為 B", "设为 B", "B로 지정", "B に設定", "Definir como B", "Elegir como B"],
    alternatives => ["Alternatives", "替代方案", "替代方案", "대안", "代替候補", "Alternativas", "Alternativas"],
    shortlist => ["Compare", "多模型比較", "多模型对比", "모델 비교", "複数モデル比較", "Comparar modelos", "Comparar modelos"],
    history => ["History", "歷史走勢", "历史走势", "추이", "履歴", "Histórico", "Historial"],
    add => ["Add a model", "加入模型", "添加模型", "모델 추가", "モデルを追加", "Adicionar modelo", "Añadir modelo"],
    remove => ["Remove", "移除", "移除", "삭제", "削除", "Remover", "Quitar"],
    no_alternative => ["No cheaper option in this score range.", "此評分範圍內沒有更便宜的模型。", "此评分范围内没有更便宜的模型。", "이 점수 범위에 더 저렴한 모델이 없습니다.", "このスコア範囲に安い候補はありません。", "Não há opções mais baratas nesta faixa.", "No hay opciones más baratas en este intervalo."],
    local_history => ["Local snapshots · UTC", "本機快照 · UTC", "本地快照 · UTC", "로컬 기록 · UTC", "ローカル記録 · UTC", "Registros locais · UTC", "Registros locales · UTC"],
    history_empty => ["Trends appear after two days of data.", "累積兩天的資料後即可查看走勢。", "积累两天的数据后即可查看走势。", "이틀분의 데이터가 쌓이면 추이가 표시됩니다.", "2日分のデータで推移を表示します。", "A tendência requer dois dias de dados.", "La tendencia necesita dos días de datos."],
    read => ["Cache read", "快取讀取", "缓存读取", "캐시 읽기", "キャッシュ読取", "Leitura de cache", "Lectura de caché"],
    mine => ["My models", "我的模型", "我的模型", "내 모델", "マイモデル", "Meus modelos", "Mis modelos"],
    unavailable => ["Model usage unavailable", "暫時無法取得模型用量", "暂时无法获取模型用量", "모델 사용량을 가져올 수 없습니다", "モデルの使用量を取得できません", "Uso de modelos indisponível", "Uso de modelos no disponible"],
    unused => ["No matching models with recorded usage", "沒有符合條件且有使用紀錄的模型", "没有符合条件且有使用记录的模型", "사용 기록이 있는 일치하는 모델이 없습니다", "使用履歴のある該当モデルはありません", "Nenhum modelo correspondente com uso registrado", "No hay modelos coincidentes con uso registrado"],
    tokens => ["tokens", "tokens", "tokens", "토큰", "トークン", "tokens", "tokens"],
    estimate => ["Estimated API cost", "API 費用試算", "API 费用估算", "예상 API 요금", "API 料金の試算", "Custo estimado da API", "Coste estimado de API"],
    write => ["Cache write", "快取寫入", "缓存写入", "캐시 쓰기", "キャッシュ書込", "Gravação em cache", "Escritura en caché"],
    unknown => ["Estimated mix", "比例估算", "比例估算", "비율 추정", "比率で推定", "Proporção estimada", "Proporción estimada"],
    cost_note => ["API estimate only. Unclassified tokens use a 3:1 input/output blend. Missing cache rates use the input price.", "僅為 API 費用試算。未分類用量按 3:1 輸入/輸出比例估算，缺少快取價格時按輸入價計算。", "仅为 API 费用估算。未分类用量按 3:1 输入/输出比例估算，缺少缓存价格时按输入价计算。", "API 예상 요금입니다. 미분류 토큰은 3:1 입출력 비율로, 캐시 요금이 없으면 입력 요금으로 계산합니다.", "API 料金の概算です。未分類分は入力3:出力1の比率、キャッシュ単価がない場合は入力単価を使います。", "Estimativa da API. Tokens não classificados usam proporção 3:1 de entrada/saída. Sem tarifa de cache, usa-se a de entrada.", "Estimación de API. Los tokens sin clasificar usan una mezcla 3:1 de entrada/salida. Sin tarifa de caché se usa la de entrada."],
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{desktop_locale, desktop_look};

    #[test]
    fn every_language_has_its_own_words() {
        assert_eq!(words(Language::Japanese).title, ROWS[0][4]);
        for row in ROWS {
            assert!(row.iter().all(|word| !word.trim().is_empty()), "{row:?}");
        }
    }

    #[test]
    fn every_word_has_glyphs() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = eframe::egui::Context::default();
        let mut settings = desktop_locale::Settings::open(profile.path(), &ctx, true);
        for language in Language::CHOICES {
            let words = ROWS.iter().map(|row| row[language.column()]);
            desktop_locale::assert_bundled(language, words);
            assert!(settings.choose(language, &ctx));
            desktop_look::install_sans(&ctx);
            let mut output = ctx.run_ui(Default::default(), |ui| {
                let font = desktop_look::font(ui, 12.0);
                for word in ROWS.iter().map(|row| row[language.column()]) {
                    let drawn = ui.fonts_mut(|fonts| fonts.has_glyphs(&font, word));
                    assert!(drawn, "{word}");
                }
            });
            output.textures_delta.clear();
        }
    }
}
