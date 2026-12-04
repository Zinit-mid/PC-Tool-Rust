//! Gợi ý app rác / quảng cáo cài sẵn trong Windows để tick nhanh ở trang Gỡ ứng dụng.
//! Danh sách lấy từ các app Win11Debloat chọn sẵn và đánh giá "safe" (Raphire/Win11Debloat, MIT,
//! xem THIRD-PARTY-NOTICES.md), bỏ bớt app nhiều người vẫn dùng (Đồng hồ/báo thức, Sticky Notes,
//! Ghi âm, Quick Assist, OneNote). Giống PCTool.Core/Uninstall/BloatCatalog.cs.
//! Chỉ là GỢI Ý: vẫn qua StoreAppPolicy + FixExecutor (chạy thử, xác nhận) như gỡ tay.

use super::store::{StoreApp, StoreAppPolicy};

pub const BLOAT_IDS: &[&str] = &[
    "Clipchamp.Clipchamp",
    "Microsoft.3DBuilder",
    "Microsoft.549981C3F5F10",
    "Microsoft.BingFinance",
    "Microsoft.BingFoodAndDrink",
    "Microsoft.BingHealthAndFitness",
    "Microsoft.BingNews",
    "Microsoft.BingSports",
    "Microsoft.BingTranslator",
    "Microsoft.BingTravel",
    "Microsoft.BingWeather",
    "Microsoft.Windows.AIHub",
    "Microsoft.PCManager",
    "Microsoft.MicrosoftPCManager",
    "Microsoft.Getstarted",
    "Microsoft.Messaging",
    "Microsoft.Microsoft3DViewer",
    "Microsoft.MicrosoftJournal",
    "Microsoft.MicrosoftOfficeHub",
    "Microsoft.MicrosoftPowerBIForWindows",
    "Microsoft.MicrosoftSolitaireCollection",
    "Microsoft.MixedReality.Portal",
    "Microsoft.NetworkSpeedTest",
    "Microsoft.Office.Sway",
    "Microsoft.OneConnect",
    "Microsoft.Print3D",
    "Microsoft.PowerAutomateDesktop",
    "Microsoft.SkypeApp",
    "Microsoft.Todos",
    "Microsoft.Windows.DevHome",
    "Microsoft.WindowsFeedbackHub",
    "Microsoft.WindowsMaps",
    "Microsoft.XboxApp",
    "Microsoft.ZuneVideo",
    "MicrosoftCorporationII.MicrosoftFamily",
    "MicrosoftTeams",
    "MSTeams",
    "ACGMediaPlayer",
    "ActiproSoftwareLLC",
    "AdobeSystemsIncorporated.AdobePhotoshopExpress",
    "Amazon.com.Amazon",
    "AmazonVideo.PrimeVideo",
    "Asphalt8Airborne",
    "AutodeskSketchBook",
    "CaesarsSlotsFreeCasino",
    "COOKINGFEVER",
    "CyberLinkMediaSuiteEssentials",
    "DisneyMagicKingdoms",
    "Disney.37853FC22B2CE",
    "DrawboardPDF",
    "Duolingo-LearnLanguagesforFree",
    "FACEBOOK.FACEBOOK",
    "FarmVille2CountryEscape",
    "Flipboard",
    "HiddenCity",
    "HULULLC.HULUPLUS",
    "iHeartRadio",
    "Facebook.Instagram",
    "king.com.BubbleWitch3Saga",
    "king.com.CandyCrushSaga",
    "king.com.CandyCrushSodaSaga",
    "LinkedInforWindows",
    "MarchofEmpires",
    "4DF9E0F8.Netflix",
    "NYTCrossword",
    "OneCalendar",
    "PandoraMediaInc",
    "PhototasticCollage",
    "PicsArt-PhotoStudio",
    "PolarrPhotoEditorAcademicEdition",
    "flaregamesGmbH.RoyalRevolt",
    "Sidia.LiveWallpaper",
    "SlingTV",
    "SpotifyAB.SpotifyMusic",
    "BytedancePte.Ltd.TikTok",
    "TuneInRadio",
    "WinZipUniversal",
];

/// Khớp như Win11Debloat (`*Id*`): tên gói chứa Id, không phân biệt hoa thường.
/// Ví dụ "A278AB0D.MarchofEmpires" khớp "MarchofEmpires".
pub fn is_bloat(package_name: &str) -> bool {
    let n = package_name.trim().to_ascii_lowercase();
    !n.is_empty()
        && BLOAT_IDS
            .iter()
            .any(|id| n.contains(&id.to_ascii_lowercase()))
}

/// App rác VÀ được phép gỡ (không phải lõi Windows, không phải thư viện).
pub fn suggest_bloat(app: &StoreApp) -> bool {
    is_bloat(&app.name) && StoreAppPolicy::evaluate(app).allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tương đương BloatCatalogTests (C#).
    #[test]
    fn matches_like_win11debloat_and_ignores_case() {
        assert!(is_bloat("Microsoft.BingNews"));
        assert!(is_bloat("microsoft.bingweather"));
        assert!(is_bloat("A278AB0D.MarchofEmpires"));
        assert!(is_bloat("king.com.CandyCrushSaga"));
        assert!(!is_bloat("Microsoft.WindowsCalculator"));
        assert!(
            !is_bloat("Microsoft.WindowsAlarms"),
            "Đồng hồ / báo thức giữ lại"
        );
        assert!(!is_bloat("Microsoft.MicrosoftStickyNotes"));
        assert!(!is_bloat("Microsoft.WindowsStore"));
        assert!(!is_bloat(""));
        assert!(!is_bloat("   "));
    }

    #[test]
    fn ids_are_unique_and_clean() {
        let mut seen = std::collections::HashSet::new();
        for id in BLOAT_IDS {
            assert!(!id.trim().is_empty() && id.trim() == *id, "{id:?}");
            assert!(seen.insert(id.to_ascii_lowercase()), "trùng {id}");
        }
    }

    #[test]
    fn suggestion_still_respects_store_policy() {
        let app = |name: &str, framework: bool| StoreApp {
            name: name.into(),
            package_full_name: format!("{name}_1.0.0.0_x64__8wekyb3d8bbwe"),
            version: "1.0.0.0".into(),
            publisher: "CN=Microsoft Corporation".into(),
            is_framework: framework,
            non_removable: false,
            signature_kind: "Store".into(),
            is_resource: false,
        };
        assert!(suggest_bloat(&app("Microsoft.BingNews", false)));
        assert!(
            !suggest_bloat(&app("Microsoft.BingNews", true)),
            "thư viện: không gợi ý"
        );
        assert!(!suggest_bloat(&app("Microsoft.WindowsCalculator", false)));
    }
}
