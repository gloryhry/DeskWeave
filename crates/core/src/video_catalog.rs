use crate::AppPaths;
use std::{collections::HashMap, path::PathBuf, sync::OnceLock};

const AERIALS_116_BASE: &str = "https://sylvan.apple.com/itunes-assets/Aerials116/v4/cb/5b/50/cb5b5035-6701-619f-9065-3d7d0e5fbef4/";
const AERIALS_126_BASE: &str = "https://sylvan.apple.com/itunes-assets/Aerials126/v4/ec/eb/c8/ecebc8d2-5486-c2b2-52ae-6f0ab2d6b65f/";
const THUMB_BASE: &str = "https://sylvan.apple.com/itunes-assets/Aerials126/v4/51/ff/08/51ff0824-8da5-78f0-e218-9e61264965bb/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCategory {
    Landscapes,
    Cities,
    Underwater,
    Space,
    Abstract,
}

impl VideoCategory {
    pub const ALL: [Self; 5] = [
        Self::Landscapes,
        Self::Cities,
        Self::Underwater,
        Self::Space,
        Self::Abstract,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Landscapes => "风景",
            Self::Cities => "城市",
            Self::Underwater => "水下",
            Self::Space => "太空",
            Self::Abstract => "Mac 抽象",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoPreset {
    pub id: String,
    pub name: &'static str,
    pub display_name: String,
    pub category: VideoCategory,
    pub video_url: String,
    pub thumbnail_url: String,
}

struct RawPreset {
    name: &'static str,
    category: VideoCategory,
    base_126: bool,
    video_file: &'static str,
    thumb_file: &'static str,
}

const fn a116(
    name: &'static str,
    category: VideoCategory,
    video_file: &'static str,
    thumb_file: &'static str,
) -> RawPreset {
    RawPreset {
        name,
        category,
        base_126: false,
        video_file,
        thumb_file,
    }
}

const fn a126(
    name: &'static str,
    category: VideoCategory,
    video_file: &'static str,
    thumb_file: &'static str,
) -> RawPreset {
    RawPreset {
        name,
        category,
        base_126: true,
        video_file,
        thumb_file,
    }
}

const RAW_PRESETS: &[RawPreset] = &[
    // Landscapes (79)
    a116(
        "Tahoe Day",
        VideoCategory::Landscapes,
        "LIGHT02_20250613_V2_sdr_4k_rate12000_240p_t2160_grover74_tsa_MTE-Modified.mov",
        "TA_L_002_thumbnail.png",
    ),
    a116(
        "Tahoe Morning",
        VideoCategory::Landscapes,
        "LIGHT01_20250623_V3_sdr_4k_rate12000_240p_t2160_grover74_tsa_nclc111.mov",
        "TA_L_001_thumbnail.png",
    ),
    a116(
        "Tahoe Evening",
        VideoCategory::Landscapes,
        "DARK01_20250703_v10_sdr_4k_rate12000_240p_t2160_grover74_tsa_nclc111.mov",
        "TA_D_001_thumbnail.png",
    ),
    a116(
        "Tahoe Night",
        VideoCategory::Landscapes,
        "DARK02_20250719_V1_FRC_240fps_sdr_4k_rate12000_240p_t2160_grover74_tsa_nclc111.mov",
        "TA_D_002_thumbnail.png",
    ),
    a116(
        "Sequoia Sunrise",
        VideoCategory::Landscapes,
        "A007C0001_Final_v2_HEVC.mov",
        "A007_C0001.png",
    ),
    a116(
        "Sequoia Morning",
        VideoCategory::Landscapes,
        "A010C0005_Final_v2_HEVC.mov",
        "A010_C0005.png",
    ),
    a116(
        "Sequoia Night",
        VideoCategory::Landscapes,
        "A018C0002_Final_v2_HEVC.mov",
        "A018_C0002.png",
    ),
    a116(
        "Cazadero",
        VideoCategory::Landscapes,
        "W010_C003_V52_FRC_sdr_4k_qp25_240p_t2160_grover401_tsa.mov",
        "Landscape_Sonoma_01@2x_W010_C003_V52.png",
    ),
    a126(
        "Sonoma Evening",
        VideoCategory::Landscapes,
        "S013_C001_F01_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "S013_C001_F01@2x.png",
    ),
    a126(
        "Sonoma Clouds",
        VideoCategory::Landscapes,
        "S011_C003_F01_FRC240fps_sdr_4k_qp18_240p_t2160_grover401_tsa.mov",
        "S011_C003_F01@2x.png",
    ),
    a126(
        "Sonoma from Above",
        VideoCategory::Landscapes,
        "S009_C018_F01_FRC240fps_sdr_4k_qp18_240p_t2160_tsa.mov",
        "S009_C018_F01@2x.png",
    ),
    a126(
        "Sonoma River",
        VideoCategory::Landscapes,
        "S005_C013_F01_FRC240fps_sdr_4k_qp18_240p_t2160_tsa.mov",
        "S005_C013_F01@2x.png",
    ),
    a116(
        "Goa Beaches",
        VideoCategory::Landscapes,
        "SDR_ann0060_flamecomp_v0003.00815886_FRC_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0060.png",
    ),
    a116(
        "Goa Coast",
        VideoCategory::Landscapes,
        "SDR_ann0080_flamecomp_v0004.00853686_sdr_4k_rate14000_240p_t2160_grover74_tsa.mov",
        "ann0080.png",
    ),
    a116(
        "Through Himalayas",
        VideoCategory::Landscapes,
        "SDR_ann0020_flamecomp_v0003.00776567_FRC_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0020.png",
    ),
    a116(
        "Himalayas Day",
        VideoCategory::Landscapes,
        "SDR_ann0090_flamecomp_v0007.00872132_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0090.png",
    ),
    a116(
        "The Ganges",
        VideoCategory::Landscapes,
        "SDR_ann0110_flamecomp_v0002.00896432_trim_FRC_sdr_4k_rate14000_240p_t2160_grover74_tsa.mov",
        "ann0110.png",
    ),
    a116(
        "Ghansali from Above",
        VideoCategory::Landscapes,
        "SDR_ann0010_flamecomp_v0007.00735687_edit_FRC_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0010.png",
    ),
    a116(
        "Himalayan Peaks",
        VideoCategory::Landscapes,
        "SDR_ann0120_flamecomp_v0011.00400416_FRC_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0120.png",
    ),
    a116(
        "Tea Gardens from Above",
        VideoCategory::Landscapes,
        "SDR_ann0040_flamecomp_v0006.00789786_sdr_4k_rate16000_240p_t2160_grover74_tsa.mov",
        "ann0040.png",
    ),
    a116(
        "Tea Gardens Day",
        VideoCategory::Landscapes,
        "SDR_ann0100_flamecomp_v0002.00880232_FRC_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0100.png",
    ),
    a116(
        "Reservoir Day",
        VideoCategory::Landscapes,
        "SDR_ann0070_flamecomp_v0008.00289423_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0070.png",
    ),
    a116(
        "Tea Gardens Mist",
        VideoCategory::Landscapes,
        "SDR_ann0130_flamecomp_v0002.00193199_FRC_sdr_4k_rate12000_240p_t2160_grover74_tsa.mov",
        "ann0130.png",
    ),
    a116(
        "California Wildflowers",
        VideoCategory::Landscapes,
        "W014_C018_F01_FRC_sdr_4k_qp29_240p_t2160_grover401_tsa.mov",
        "W014_C018_F01@2x.png",
    ),
    a116(
        "California State Route 58, Carrizo Plain, California",
        VideoCategory::Landscapes,
        "W015_C010_F01_clipF0F4200_sdr_4k_qp31_240p_t2160_grover401_tsa.mov",
        "W015_C010_F01@2x.png",
    ),
    a116(
        "California Wildflowers",
        VideoCategory::Landscapes,
        "W015_C006_F01_FRC_sdr_4k_qp28_240p_t2160_grover401_tsa.mov",
        "W015_C006_F01@2x.png",
    ),
    a116(
        "Del Norte Coast Redwoods State Park, California",
        VideoCategory::Landscapes,
        "R010_C003_F02_sdr_4k_qp26_240p_t2160_grover401_tsa.mov",
        "R010_C003_F01@2x.png",
    ),
    a116(
        "Redwoods",
        VideoCategory::Landscapes,
        "R013_C039_F01_FRC_sdr_4k_qp27_240p_t2160_grover401_tsa.mov",
        "R013_C039_F01@2x.png",
    ),
    a116(
        "China Beach, Curry County, Oregon",
        VideoCategory::Landscapes,
        "R006_C013_S05_FRC_sdr_4k_qp24_240p_t2160_grover401_tsa.mov",
        "R006_C013_S05@2x.png",
    ),
    a116(
        "Secret Beach, Brookings, Oregon",
        VideoCategory::Landscapes,
        "R004_C012_F01_FRC_sdr_4k_qp32_240p_t2160_grover401_tsa.mov",
        "R004_C012_F01@2x.png",
    ),
    a116(
        "Monument Valley, Utah",
        VideoCategory::Landscapes,
        "M012_C065_S04_FRC240fps_sdr_4k_qp22_240p_t2160_grover401_tsa.mov",
        "M012_C065_S04@2x.png",
    ),
    a116(
        "Coal Mine Canyon, Arizona",
        VideoCategory::Landscapes,
        "M013_C012_F01_FRC240fps_sdr_4k_qp25_240p_t2160_grover401_tsa.mov",
        "M013_C012_F01@2x.png",
    ),
    a116(
        "Twilight, Forbidding, and Cascade Canyon, Lake Powell, Utah",
        VideoCategory::Landscapes,
        "M010_C009_F01_FRC_sdr_4k_qp22_240p_t2160_grover401_tsa.mov",
        "M010_C009_F01@2x.png",
    ),
    a116(
        "Cathedral Canyon, Lake Powell, Utah",
        VideoCategory::Landscapes,
        "M010_C005_F01_clipF6556F13846_sdr_4k_qp23_240p_t2160_grover401_tsa.mov",
        "M010_C005_F01@2x.png",
    ),
    a116(
        "Olympia Bar, Lake Powell, Utah",
        VideoCategory::Landscapes,
        "M005_C017_F01_FRC_sdr_4k_qp22_240p_t2160_grover401_tsa.mov",
        "M005_C017_F01@2x.png",
    ),
    a116(
        "Monument Valley, Utah",
        VideoCategory::Landscapes,
        "M007_C007_F02_sdr_4k_qp20_240p_t2160_grover401_tsa.mov",
        "M007_C007_F01@2x.png",
    ),
    a116(
        "Factory Butte, Wayne County, Utah",
        VideoCategory::Landscapes,
        "M012_C023_S04_FRC_sdr_4k_qp22_240p_t2160_grover401_tsa.mov",
        "M012_C023_S04@2x.png",
    ),
    a126(
        "Grand Canyon",
        VideoCategory::Landscapes,
        "G010_C026_UHD_SDR_v02_240fps_5e903ed6-1acf-495d-a0b5-8a9dd94df96bq26_sRGB_tsa.mov",
        "Landscapes_GrandCanyon_01@2x.png",
    ),
    a116(
        "Grand Canyon",
        VideoCategory::Landscapes,
        "G007_C004_UHD_SDR_FRC240fps_sdr_4k_qp24_240p_t2160_tsa.mov",
        "Landscapes_GrandCanyon_04@2x.png",
    ),
    a116(
        "Grand Canyon",
        VideoCategory::Landscapes,
        "G009_C003_UHD_SDR_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Landscapes_GrandCanyon_05@2x.png",
    ),
    a116(
        "Grand Canyon",
        VideoCategory::Landscapes,
        "G009_C014_UHD_SDR_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Landscapes_GrandCanyon_02@2x.png",
    ),
    a116(
        "Grand Canyon",
        VideoCategory::Landscapes,
        "G008_C015_UHD_SDR_240fps_65f07d0e-f0bf-4e5d-8e09-71ff632c7b92q26_sRGB_tsa.mov",
        "Landscapes_GrandCanyon_03@2x.png",
    ),
    a116(
        "Liwa",
        VideoCategory::Landscapes,
        "comp_LW_L001_C006_PSNK_DENOISE_v02_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp20_240p_t2160_tsa.mov",
        "comp_LW_L001_C006_PSNK_DENOISE_v02_SDR_PS_FINAL_20180709_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Liwa",
        VideoCategory::Landscapes,
        "comp_LW_L001_C003__PSNK_DENOISE_v04_SDR_PS_FINAL_20180803_FRC_sdr_4k_qp22_240p_t2160_tsa.mov",
        "comp_LW_L001_C003__PSNK_DENOISE_v04_SDR_PS_FINAL_20180803_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Scotland",
        VideoCategory::Landscapes,
        "S006_C007_UHD_SDR_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Landscapes_Scotland_02@2x.png",
    ),
    a116(
        "Scotland",
        VideoCategory::Landscapes,
        "S003_C020_UHD_SDR_FRC240fps_sdr_4k_qp25_240p_t2160_tsa.mov",
        "Landscapes_Scotland_03@2x.png",
    ),
    a116(
        "Scotland",
        VideoCategory::Landscapes,
        "S005_C015_UHD_SDR_FRC_sdr_4k_grover401qp32_240p_t2160_tsa.mov",
        "Landscapes_Scotland_01@2x.png",
    ),
    a126(
        "Iceland",
        VideoCategory::Landscapes,
        "I003_C008__0623CJ_UHD_SDR_240fps_ace2a32f-f189-4206-ba4c-e395fb1b4ea4q23_sRGB_tsa.mov",
        "Landscapes_Iceland_03@2x.png",
    ),
    a116(
        "Iceland",
        VideoCategory::Landscapes,
        "I005_C008_CROP_UHD_SDR_FRC240fps_sdr_4k_qp21_240p_t2160_tsa.mov",
        "Landscapes_Iceland_07@2x.png",
    ),
    a116(
        "Iceland",
        VideoCategory::Landscapes,
        "I004_C014_UHD_SDR_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Landscapes_Iceland_02@2x.png",
    ),
    a116(
        "Iceland",
        VideoCategory::Landscapes,
        "I003_C011_0623P8_UHD_SDR_FRC240fps_sdr_4k_qp22_240p_t2160_tsa.mov",
        "Landscapes_Iceland_05@2x.png",
    ),
    a116(
        "Iceland",
        VideoCategory::Landscapes,
        "I003_C004_UHD_SDR_FRC240fps_sdr_4k_qp22_240p_t2160_tsa.mov",
        "Landscapes_Iceland_01@2x.png",
    ),
    a116(
        "Iceland",
        VideoCategory::Landscapes,
        "I003_C005_UHD_SDR_240fps_10d589e5-2709-4c6d-8ae0-a3e0e1e1cb37q18_sRGB_tsa.mov",
        "Landscapes_Iceland_04@2x.png",
    ),
    a116(
        "Iceland",
        VideoCategory::Landscapes,
        "I003_C015_UHD_SDR_FRC240fps_sdr_4k_qp22_240p_t2160_tsa.mov",
        "Landscapes_Iceland_06@2x.png",
    ),
    a126(
        "Patagonia",
        VideoCategory::Landscapes,
        "P001_C005_UHD_SDR_240fps_89dfd1a5-485c-4572-8e9e-757bd06bcfa3q20_sRGB_tsa.mov",
        "Landscapes_Patagonia_02@2x.png",
    ),
    a116(
        "Patagonia",
        VideoCategory::Landscapes,
        "P005_C002_UHD_SDR_FRC240fps_sdr_4k_qp21_240p_t2160_tsa.mov",
        "Landscapes_Patagonia_03@2x.png",
    ),
    a116(
        "Patagonia",
        VideoCategory::Landscapes,
        "P007_C027_UHD_SDR_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Landscapes_Patagonia_04@2x.png",
    ),
    a126(
        "Patagonia",
        VideoCategory::Landscapes,
        "P006_C002_UHD_SDR_240fps_e99d74b1-ff85-422a-b553-5563571594a1q17_sRGB_tsa.mov",
        "Landscapes_Patagonia_01@2x.png",
    ),
    a116(
        "Hawaii",
        VideoCategory::Landscapes,
        "comp_H004_C009_PS_v01_SDR_PS_20180925_FRC240fps_sdr_4k_qp19_240p_t2160_tsa.mov",
        "Landscapes_Hawaii_02@2x.png",
    ),
    a126(
        "Hawaii",
        VideoCategory::Landscapes,
        "comp_H007_C003_PS_v01_SDR_PS_20180925_240fps_ad61d98e-fb4b-41c7-b981-9ff4b8a2ef27q25_sRGB_tsa.mov",
        "Landscapes_Hawaii_01@2x.png",
    ),
    a116(
        "Hawaii",
        VideoCategory::Landscapes,
        "comp_H012_C009_PS_v01_SDR_PS_20180925_FRC_sdr_4k_qp24_240p_t2160_tsa.mov",
        "comp_H012_C009_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Hawaii",
        VideoCategory::Landscapes,
        "comp_H005_C012_PS_v01_SDR_PS_20180925_FRC_sdr_4k_qp26_240p_t2160_tsa.mov",
        "comp_H005_C012_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Hawaii",
        VideoCategory::Landscapes,
        "comp_H004_C007_PS_v02_SDR_PS_20180925_FRC_sdr_4k_qp19_240p_t2160_tsa.mov",
        "comp_H004_C007_PS_v02_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Landscapes,
        "comp_C003_C003_PS_v01_SDR_PS_20180925_FRC240fps_sdr_4k_qp17_240p_t2160_tsa.mov",
        "Landscapes_China_01@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Landscapes,
        "comp_C004_C003_PS_v01_SDR_PS_20180925_240fps_8a74d51b-9b6c-4cde-8286-1108585c6aabq17_tsa_sRGB.mov",
        "Landscapes_China_02@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Landscapes,
        "comp_CH_C002_C005_PSNK_v05_SDR_PS_FINAL_20180709_FRC240fps_sdr_4k_qp26_240p_t2160_tsa.mov",
        "Landscapes_China_03@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Landscapes,
        "comp_CH_C007_C011_PSNK_v02_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp25_240p_t2160_tsa.mov",
        "comp_CH_C007_C011_PSNK_v02_SDR_PS_FINAL_20180709_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Landscapes,
        "comp_CH_C007_C004_PSNK_v02_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp26_240p_t2160_tsa.mov",
        "comp_CH_C007_C004_PSNK_v02_SDR_PS_FINAL_20180709_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Landscapes,
        "comp_C001_C005_PS_v01_SDR_PS_20180925_FRC_sdr_4k_qp21_240p_t2160_tsa.mov",
        "comp_C001_C005_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y005_C003_UHD_SDR_FRC240fps_sdr_4k_qp18_240p_t2160_tsa.mov",
        "Landscapes_Yosemite_05@2x.png",
    ),
    a116(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y004_C015_UHD_SDR_240fps_1b32206c-d1ff-4c0b-88ee-f15346c59daaq19_sRGB_tsa.mov",
        "Landscapes_Yosemite_07@2x.png",
    ),
    a116(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y009_C015_UHD_SDR_FRC240fps_sdr_4k_qp23_240p_t2160_tsa.mov",
        "Landscapes_Yosemite_04@2x.png",
    ),
    a116(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y002_C013_UHD_SDR_FRC240fps_sdr_4k_qp22_240p_t2160_tsa.mov",
        "Landscapes_Yosemite_06@2x.png",
    ),
    a126(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y011_C008_FIN_UHD_SDR_240fps_f3150c20-ef0d-4a53-9535-ce4a3e65ed79q22_sRGB_tsa.mov",
        "Landscapes_Yosemite_03@2x.png",
    ),
    a116(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y003_C009_UHD_SDR_FRC240fps_sdr_4k_qp23_240p_t2160_tsa.mov",
        "Landscapes_Yosemite_02@2x.png",
    ),
    a116(
        "Yosemite",
        VideoCategory::Landscapes,
        "Y011_C001_UHD_SDR_FRC240fps_sdr_4k_qp22_240p_t2160_tsa.mov",
        "Landscapes_Yosemite_01@2x.png",
    ),
    a116(
        "Greenland",
        VideoCategory::Landscapes,
        "comp_GL_G010_C006_PSNK_NOSUN_v12_SDR_PS_FINAL_20180709_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Landscapes_Greenland_03@2x.png",
    ),
    a116(
        "Greenland",
        VideoCategory::Landscapes,
        "comp_GL_G002_C002_PSNK_v03_SDR_PS_20180925_FRC240fps_sdr_4k_qp23_240p_t2160_tsa.mov",
        "Landscapes_Greenland_01@2x.png",
    ),
    a126(
        "Greenland",
        VideoCategory::Landscapes,
        "comp_GL_G004_C010_PSNK_v04_SDR_PS_FINAL_20180709_240fps_54d7bb68-1b1d-4c05-9cd7-7eefd4de1b28q19_sRGB_tsa.mov",
        "Landscapes_Greenland_02@2x.png",
    ),
    // Cities (30)
    a116(
        "New York",
        VideoCategory::Cities,
        "comp_N013_C004_PS_v01_SDR_PS_20180925_FRC240fps_sdr_4k_qp22_240p_t2160_tsa.mov",
        "Cities_NewYork_02@2x.png",
    ),
    a116(
        "New York",
        VideoCategory::Cities,
        "comp_N003_C006_PS_v01_SDR_PS_20180925_240fps_d5d9b36c-937b-45b5-b57c-d532c300fc07q20_sRGB_tsa.mov",
        "Cities_NewYork_03@2x.png",
    ),
    a116(
        "New York",
        VideoCategory::Cities,
        "comp_N008_C009_PS_v01_SDR_PS_20180925_240fps_2f1e8a37-c8e6-4107-92bf-c9a94b585bedq21_tsa_sRGB.mov",
        "Cities_NewYork_01@2x.png",
    ),
    a116(
        "New York",
        VideoCategory::Cities,
        "comp_N008_C003_PS_v01_SDR_PS_20180925_FRC_sdr_4k_qp18_240p_t2160_tsa.mov",
        "comp_N008_C003_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_A007_C017_01156B_v02_SDR_PS_20180925_240fps_364b651c-090a-4d73-9656-f6cab8ffbd45q20_tsa_sRGB.mov",
        "Cities_SanFrancisco_01@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_A013_C012_0122D6_CC_v01_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp21_240p_t2160_tsa.mov",
        "Cities_SanFrancisco_03@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_1223LV_FLARE_v21_SDR_PS_FINAL_20180709_sdr_4k_qp15_240p_t2160_tsa.mov",
        "Cities_SanFrancisco_02@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_A015_C018_0128ZS_v03_SDR_PS_FINAL_20180709__FRC_sdr_4k_qp24_240p_t2160_tsa.mov",
        "comp_A015_C018_0128ZS_v03_SDR_PS_FINAL_20180709__SDR_4K_HEVC@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_A012_C014_1223PT_v53_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp21_240p_t2160_tsa.mov",
        "comp_A012_C014_1223PT_v53_SDR_PS_FINAL_20180709_F0F8700_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_A006_C003_1219EE_CC_v01_SDR_PS_FINAL_20180709_sdr_4k_qp23_240p_t2160_tsa.mov",
        "comp_A006_C003_1219EE_CC_v01_SDR_PS_FINAL_20180709_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "San Francisco",
        VideoCategory::Cities,
        "comp_A008_C007_011550_CC_v01_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp22_240p_t2160_tsa.mov",
        "comp_A008_C007_011550_CC_v01_SDR_PS_FINAL_20180709_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Los Angeles",
        VideoCategory::Cities,
        "comp_LA_A005_C009_PSNK_ALT_v09_SDR_PS_201809134_240fps_bacf2a31-3a9a-4fe2-ba3b-cce4aa6855d4q21_sRGB_tsa.mov",
        "Cities_LosAngeles_01@2x.png",
    ),
    a116(
        "Los Angeles",
        VideoCategory::Cities,
        "comp_LA_A008_C004_ALTB_ED_FROM_FLAME_RETIME_v46_SDR_PS_20180917_fcp_sharpen2p5_FRC240fps_sdr_4k_qp23_240p_t2160_tsa.mov",
        "Cities_LosAngeles_02@2x.png",
    ),
    a116(
        "Los Angeles",
        VideoCategory::Cities,
        "comp_LA_A006_C008_PSNK_ALL_LOGOS_v10_SDR_PS_FINAL_20180801_240fps_a9350064-5869-41c2-9422-05f93a075390q23_sRGB_tsa.mov",
        "Cities_LosAngeles_03@2x.png",
    ),
    a116(
        "Los Angeles",
        VideoCategory::Cities,
        "comp_LA_A009_C009_PSNK_v02_SDR_PS_FINAL_20180709_FRC_sdr_4k_qp14_240p_t2160_tsa.mov",
        "comp_LA_A009_C009_PSNK_v02_SDR_PS_FINAL_20180709_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Los Angeles",
        VideoCategory::Cities,
        "comp_LA_A006_C004_v01_SDR_FINAL_PS_20180730_FRC_sdr_4k_qp18_240p_t2160_tsa.mov",
        "comp_LA_A006_C004_v01_SDR_FINAL_PS_20180730_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Los Angeles",
        VideoCategory::Cities,
        "comp_LA_A011_C003_DGRN_LNFIX_STAB_v57_SDR_PS_20181002_FRC_sdr_4k_qp24_240p_t2160_tsa.mov",
        "comp_LA_A011_C003_DGRN_LNFIX_STAB_v57_SDR_PS_20181002_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Hong Kong",
        VideoCategory::Cities,
        "comp_HK_H004_C008_PSNK_v19_SDR_PS_20180914_fcp_sharpen1p7_FRC240fps_sdr_4k_qp26_240p_t2160_tsa.mov",
        "Cities_HongKong_01@2x.png",
    ),
    a116(
        "Hong Kong",
        VideoCategory::Cities,
        "comp_HK_H004_C013_v05_FRC_sdr_4k_qp26_240p_t2160_tsa.mov",
        "HK_H004_C013_4K_SDR_HEVC@2x.png",
    ),
    a116(
        "Hong Kong",
        VideoCategory::Cities,
        "comp_HK_H004_C010_PSNK_v08_SDR_PS_20181009_FRC_sdr_4k_qp18_240p_t2160_tsa.mov",
        "comp_HK_H004_C010_PSNK_v08_SDR_PS_20181009_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Hong Kong",
        VideoCategory::Cities,
        "comp_HK_B005_C011_PSNK_v16_SDR_PS_20180914_FRC_sdr_4k_grover401qp27_240p_t2160_tsa.mov",
        "comp_HK_B005_C011_PSNK_v16_SDR_PS_20180914_SDR_4K_HEVC@2x.png",
    ),
    a126(
        "London",
        VideoCategory::Cities,
        "comp_L012_c002_PS_v01_SDR_PS_20180925_240fps_cfbcb818-c9b3-42bd-9e77-9c940f73f01aq19_sRGB_tsa.mov",
        "Cities_London_01@2x.png",
    ),
    a116(
        "London",
        VideoCategory::Cities,
        "comp_L010_C006_PS_v01_SDR_PS_20180925_sdr_4k_qp19_240p_t2160_tsa.mov",
        "comp_L010_C006_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "London",
        VideoCategory::Cities,
        "comp_L004_C011_PS_v01_SDR_PS_20180925_FRC_sdr_4k_qp21_240p_t2160_tsa.mov",
        "comp_L004_C011_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "London",
        VideoCategory::Cities,
        "comp_L007_C007_PS_v01_SDR_PS_20180925_FRC_sdr_4k_qp25_240p_t2160_tsa.mov",
        "comp_L007_C007_PS_v01_SDR_PS_20180925_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Dubai",
        VideoCategory::Cities,
        "comp_DB_D002_C003_PSNK_v04_SDR_PS_20180914_240fps_74088e40-f8e4-4876-920c-af0e62aa1a60q19_sRGB_tsa.mov",
        "Cities_Dubai_01@2x.png",
    ),
    a116(
        "Dubai",
        VideoCategory::Cities,
        "comp_DB_D011_C010_PSNK_DENOISE_v20_SDR_PS_20181009_240fps_07b415f6-c541-4cff-b7ab-b0087b315aecq24_tsa_sRGB.mov",
        "Cities_Dubai_02@2x.png",
    ),
    a116(
        "Dubai",
        VideoCategory::Cities,
        "comp_DB_D001_C005_COMP_PSNK_v12_SDR_PS_20180912_FRC_sdr_4k_qp26_240p_t2160_tsa.mov",
        "comp_DB_D001_C005_COMP_PSNK_v12_SDR_PS_20180912_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Dubai",
        VideoCategory::Cities,
        "comp_DB_D008_C010_PSNK_v21_SDR_PS_20180914_sdr_4k_qp26_240p_t2160_tsa.mov",
        "comp_DB_D008_C010_PSNK_v21_SDR_PS_20180914_F0F16157_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Dubai",
        VideoCategory::Cities,
        "comp_DB_D001_C001_PSNK_v06_SDR_PS_20180824_sdr_4k_qp27_240p_t2160_tsa.mov",
        "comp_DB_D001_C001_PSNK_v06_SDR_PS_20180824_SDR_4K_HEVC@2x.png",
    ),
    // Underwater (21)
    a116(
        "Palau Jellies",
        VideoCategory::Underwater,
        "PA_A001_C007_SDR_20190717_240fps_7c3c9b51-37bd-415e-aee7-c18a096667e4q20_sRGB_tsa.mov",
        "Underwater_PalauJellies_01@2x.png",
    ),
    a116(
        "Palau Jellies",
        VideoCategory::Underwater,
        "PA_A010_C007_SDR_20190717_240fps_e955ffdd-21c5-456a-a44b-0429aa869c61q24_sRGB_tsa.mov",
        "Underwater_PalauJellies_02@2x.png",
    ),
    a116(
        "Palau Jellies",
        VideoCategory::Underwater,
        "PA_A002_C009_SDR_20190730_ALT01_FRC_sdr_4k_qp20_240p_t2160_tsa.mov",
        "PA_A002_C009_SDR_20190730_ALT01_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Tahiti Waves",
        VideoCategory::Underwater,
        "TH_804_A001_8_SDR_20191031_240fps_e79c4f82-9068-40c2-afc6-0d6ad48aa70eq19_sRGB_tsa.mov",
        "Underwater_TahitiWaves_02@2x.png",
    ),
    a116(
        "Tahiti Waves",
        VideoCategory::Underwater,
        "TH_803_A001_8_SDR_20191031_240fps_b602776f-63ed-45cf-89d0-b0dfa4660cf7q31_sRGB_tsa.mov",
        "Underwater_TahitiWaves_01@2x.png",
    ),
    a116(
        "Gray Reef Sharks",
        VideoCategory::Underwater,
        "FK_U009_C004_SDR_20191220_FRC_sdr_4k_qp18_240p_t2160_tsa.mov",
        "FK_U009_C004_SDR_20191220_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Palau Coral",
        VideoCategory::Underwater,
        "PA_A004_C003_SDR_20190719_240fps_ee722c45-c37e-467e-ad34-d86898486facq29_sRGB_tsa.mov",
        "Underwater_PalauCoral_01@2x.png",
    ),
    a116(
        "Costa Rica Dolphins",
        VideoCategory::Underwater,
        "CR_A009_C007_SDR_20191113_FRC240fps_dpmdq17_tsa.mov",
        "Underwater_CostaRicaDolphins_01@2x.png",
    ),
    a116(
        "Sea Stars",
        VideoCategory::Underwater,
        "BO_A012_C031_SDR_20190726_FRC_sdr_4k_qp26_240p_t2160_tsa.mov",
        "BO_A012_C031_SDR_20190726_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Bumpheads",
        VideoCategory::Underwater,
        "BO_A014_C008_SDR_20190719_FRC_sdr_4k_grover341qp32_240p_t2160_tsa.mov",
        "BO_A014_C008_SDR_20190719_SDR_4K_HEVC@2x.png",
    ),
    a126(
        "California Kelp Forest",
        VideoCategory::Underwater,
        "CA_A016_C002_SDR_20191114_240fps_21aa64e8-2a10-48c8-bc1a-96e9fa872ef5q25_sRGB_tsa.mov",
        "Underwater_CaliforniaKelpForest_01@2x.png",
    ),
    a126(
        "Barracuda",
        VideoCategory::Underwater,
        "BO_A018_C029_SDR_20190812_240fps_7e014e89-e09c-4842-ae69-94c585f77aceq21_sRGB_tsa.mov",
        "Underwater_Barracuda_01@2x.png",
    ),
    a116(
        "Alaskan Jellies",
        VideoCategory::Underwater,
        "AK_A003_C014_SDR_20191113_240fps_e63a81f1-412d-4a76-bb6e-370980b4bd80q26_sRGB_tsa.mov",
        "Underwater_AlaskanJellies_02@2x.png",
    ),
    a116(
        "Alaskan Jellies",
        VideoCategory::Underwater,
        "AK_A004_C012_SDR_20191217_240fps_dbcfb14a-bb2b-4cf1-b171-acf85ce92960q20_sRGB_tsa.mov",
        "Underwater_AlaskanJellies_01@2x.png",
    ),
    a116(
        "Seals",
        VideoCategory::Underwater,
        "SE_A016_C009_SDR_20190717_FRC240fps_sdr_4k_grover402qp26_240p_t2160_tsa.mov",
        "Underwater_Seals_01@2x.png",
    ),
    a126(
        "Humpback Whale",
        VideoCategory::Underwater,
        "WH_D004_L014_SDR_20191031_240fps_39bd3ba0-b3c3-4d46-8daa-ec23be081676q24_sRGB_tsa.mov",
        "Underwater_HumpbackWhale_01@2x.png",
    ),
    a116(
        "Jacks",
        VideoCategory::Underwater,
        "BO_A014_C023_SDR_20190717_240fps_fc33a391-4b78-41be-b2f4-8e66ff4568c6q29_sRGB_tsa.mov",
        "Underwater_Jacks_01@2x.png",
    ),
    a116(
        "Kelp",
        VideoCategory::Underwater,
        "KP_A010_C002_SDR_20190717_FRC_sdr_4k_qp16_240p_t2160_tsa.mov",
        "KP_A010_C002_SDR_20190717_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Cownose Rays",
        VideoCategory::Underwater,
        "MEX_A006_C008_SDR_20190923_FRC_sdr_4k_qp25_240p_t2160_tsa.mov",
        "MEX_A006_C008_SDR_20190923_SDR_4K_HEVC@2x.png",
    ),
    a126(
        "California Dolphins",
        VideoCategory::Underwater,
        "DL_B002_C011_SDR_20191122_240fps_521bacfa-65b2-4938-92b1-4d069187ddfcq24_sRGB_tsa.mov",
        "Underwater_CaliforniaDolphins_01@2x.png",
    ),
    a116(
        "Red Sea Coral",
        VideoCategory::Underwater,
        "RS_A008_C010_SDR_20191218_FRC_sdr_4k_qp30_240p_t2160_tsa.mov",
        "RS_A008_C010_SDR_20191218_SDR_4K_HEVC@2x.png",
    ),
    // Space (22)
    a116(
        "New Zealand",
        VideoCategory::Space,
        "comp_A105_C003_0212CT_FLARE_v10_SDR_PS_FINAL_20180711_240fps_42a87da5-4106-4b01-9b72-5f08d7174865q19_sRGB_tsa.mov",
        "Space_NewZealand_01@2x.png",
    ),
    a116(
        "Sahara and Italy",
        VideoCategory::Space,
        "comp_A009_C001_010181A_v09_SDR_PS_FINAL_20180725_240fps_507c8aaf-3dcb-4a4f-ac58-4baa7f7b9254q20_tsa_sRGB.mov",
        "Space_Sahara_Italy_01@2x.png",
    ),
    a116(
        "North America Aurora",
        VideoCategory::Space,
        "comp_GMT314_139M_170NC_NORTH_AMERICA_AURORA__COMP_v22_SDR_20181206_v12CC_FRC240fps_sdr_4k_qp18_240p_t2160_tsa.mov",
        "Space_NorthAmericaAurora_01@2x.png",
    ),
    a116(
        "China",
        VideoCategory::Space,
        "comp_GMT329_113NC_396B_1105_CHINA_v04_SDR_FINAL_20180706_FRC_sdr_4k_grover402qp24_240p_t2160_tsa.mov",
        "comp_GMT329_113NC_396B_1105_CHINA_v04_SDR_FINAL_20180706_F900F2700_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Southern California to Baja",
        VideoCategory::Space,
        "comp_A114_C001_0305OT_v10_SDR_FINAL_22062018_240fps_c137cb87-3eb8-45c7-a347-6377d9432eefq22_sRGB_tsa.mov",
        "Space_SouthernCalifornia_Baja_01@2x.png",
    ),
    a116(
        "West Africa to the Alps",
        VideoCategory::Space,
        "comp_A001_C004_1207W5_v23_SDR_FINAL_20180706_FRC240fps_sdr_4k_qp19_240p_t2160_tsa.mov",
        "Space_WestAfrica_Alps_01@2x.png",
    ),
    a116(
        "Antarctica",
        VideoCategory::Space,
        "comp_GMT110_112NC_364D_1054_AURORA_ANTARTICA__COMP_FINAL_v34_PS_SDR_20181107_240fps_747b215c-eab2-417b-affe-ba6407f14d81q17_sRGB_tsa.mov",
        "Space_Antarctica_01@2x.png",
    ),
    a116(
        "Africa and the Middle East",
        VideoCategory::Space,
        "comp_A103_C002_0205DG_v12_SDR_FINAL_20180706_240fps_20f90202-ebab-4cfa-b422-6480e42d14f3q15_sRGB_tsa.mov",
        "Space_Africa_MiddleEast_01@2x.png",
    ),
    a116(
        "California to Vegas",
        VideoCategory::Space,
        "comp_GMT306_139NC_139J_3066_CALI_TO_VEGAS_v08_SDR_PS_20180824_FRC_sdr_4k_qp24_240p_t2160_tsa.mov",
        "comp_GMT306_139NC_139J_3066_CALI_TO_VEGAS_v08_SDR_PS_20180824_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Atlantic Ocean to Spain and France",
        VideoCategory::Space,
        "comp_A001_C001_120530_v04_SDR_FINAL_20180706_240fps_d64ae958-3d0d-4e8c-8ae8-5d33f843c2a3q17_sRGB_tsa.mov",
        "Space_AtlanticOcean_Spain_France_01@2x.png",
    ),
    a116(
        "Korea and Japan Night",
        VideoCategory::Space,
        "comp_GMT026_363A_103NC_E1027_KOREA_JAPAN_NIGHT_v18_SDR_PS_20180907_240fps_0d0095d4-5875-4d43-a1a8-7dc915b11b9dq24_sRGB_tsa.mov",
        "Space_Korea_Japan_01@2x.png",
    ),
    a126(
        "Caribbean",
        VideoCategory::Space,
        "comp_A108_C001_v09_SDR_FINAL_22062018_240fps_cb12b871-5161-41a3-91e2-73b8a82f5425q21_sRGB_tsa.mov",
        "Space_Caribbean_02@2x.png",
    ),
    a116(
        "Caribbean",
        VideoCategory::Space,
        "comp_A105_C002_v06_SDR_FINAL_25062018_FRC240fps_sdr_4k_qp24_240p_t2160_tsa.mov",
        "Space_Caribbean_01@2x.png",
    ),
    a126(
        "Nile Delta",
        VideoCategory::Space,
        "comp_A050_C004_1027V8_v16_SDR_FINAL_20180706_240fps_42f29097-fda3-4ff3-be89-dbfb8bf5b3e9q23_sRGB_tsa.mov",
        "Space_NileDelta_01@2x.png",
    ),
    a116(
        "Ireland to Asia",
        VideoCategory::Space,
        "comp_GMT329_117NC_401C_1037_IRELAND_TO_ASIA_v48_SDR_PS_FINAL_20180725_FRC240fps_sdr_4k_qp21_240p_t2160_tsa.mov",
        "Space_Ireland_Asia_01@2x.png",
    ),
    a116(
        "Australia",
        VideoCategory::Space,
        "comp_GMT060_117NC_363D_1034_AUSTRALIA_v35_SDR_PS_FINAL_20180731_FRC_sdr_4k_qp20_240p_t2160_tsa.mov",
        "comp_GMT060_117NC_363D_1034_AUSTRALIA_v35_SDR_PS_FINAL_20180731_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "South Africa to North Asia",
        VideoCategory::Space,
        "comp_A351_C001_v06_SDR_PS_20180725_sdr_4k_qp19_240p_t2160_tsa.mov",
        "comp_A351_C001_v06_SDR_PS_20180725_SDR_4K_HEVC@2x.png",
    ),
    a116(
        "Africa Night",
        VideoCategory::Space,
        "comp_GMT312_162NC_139M_1041_AFRICA_NIGHT_v14_SDR_FINAL_20180706_FRC240fps_sdr_4k_qp23_240p_t2160_tsa.mov",
        "Space_AfricaNight_01@2x.png",
    ),
    a116(
        "Caribbean Day",
        VideoCategory::Space,
        "comp_GMT308_139K_142NC_CARIBBEAN_DAY_v09_SDR_FINAL_22062018_240fps_dcf5f5e1-b86b-4f19-9a28-7ed9ac23cb51q19_sRGB_tsa.mov",
        "Space_CaribbeanDay_01@2x.png",
    ),
    a116(
        "New York Night",
        VideoCategory::Space,
        "comp_GMT307_136NC_134K_8277_NY_NIGHT_01_v25_SDR_PS_20180907_FRC240fps_sdr_4k_qp20_240p_t2160_tsa.mov",
        "Space_NewYork_01@2x.png",
    ),
    a116(
        "Italy to Asia",
        VideoCategory::Space,
        "comp_GMT329_113NC_396B_1105_ITALY_v03_SDR_FINAL_20180706_FRC240fps_sdr_4k_qp21_240p_t2160_tsa.mov",
        "Space_Italy_Asia_01@2x.png",
    ),
    a116(
        "Iran and Afghanistan",
        VideoCategory::Space,
        "comp_A083_C002_1130KZ_v04_SDR_PS_FINAL_20180725_240fps_8572bbed-c0af-4af1-b604-d272a4253d3aq13_sRGB_tsa.mov",
        "Space_Iran_Afghanistan_01@2x.png",
    ),
    // Abstract (4)
    a116(
        "Mac Purple",
        VideoCategory::Abstract,
        "Silver_Comp_2x_Crop_v0041_4xFRC_sdr_4k_rate10000_240p_t3524_grover74_tsa.mov",
        "MacOS_WP_Silver_356x356_P3_Thumbnail.png",
    ),
    a116(
        "Mac Blue",
        VideoCategory::Abstract,
        "Blue_Comp_2x_Crop_v0041_4xFRC_sdr_4k_rate10000_240p_t3524_grover74_tsa.mov",
        "MacOS_WP_Blue_356x356_P3_Thumbnail.png",
    ),
    a116(
        "Mac Pink",
        VideoCategory::Abstract,
        "Pink_Comp_2x_Crop_v0041_4xFRC_sdr_4k_rate10000_240p_t3524_grover74_tsa.mov",
        "MacOS_WP_Pink_356x356_P3_Thumbnail.png",
    ),
    a116(
        "Mac Yellow",
        VideoCategory::Abstract,
        "Yellow_Comp_2x_Crop_v0041_4xFRC_sdr_4k_rate10000_240p_t3524_grover74_tsa.mov",
        "MacOS_WP_Yellow_356x356_P3_Thumbnail.png",
    ),
];

fn catalog_hash(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn video_catalog() -> &'static [VideoPreset] {
    static CATALOG: OnceLock<Vec<VideoPreset>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut totals_by_cat_name: HashMap<(VideoCategory, &'static str), usize> = HashMap::new();
        let mut totals_by_name: HashMap<&'static str, usize> = HashMap::new();
        for raw in RAW_PRESETS {
            *totals_by_cat_name
                .entry((raw.category, raw.name))
                .or_insert(0) += 1;
            *totals_by_name.entry(raw.name).or_insert(0) += 1;
        }
        let mut seen_by_cat_name: HashMap<(VideoCategory, &'static str), usize> = HashMap::new();
        RAW_PRESETS
            .iter()
            .map(|raw| {
                let count_in_cat = totals_by_cat_name[&(raw.category, raw.name)];
                let count_global = totals_by_name[raw.name];
                let idx = seen_by_cat_name
                    .entry((raw.category, raw.name))
                    .and_modify(|v| *v += 1)
                    .or_insert(1);
                let display_name = if count_in_cat > 1 {
                    format!("{} {}", raw.name, *idx)
                } else if count_global > 1 {
                    format!("{} ({})", raw.name, raw.category.label())
                } else {
                    raw.name.to_owned()
                };
                let video_url = format!(
                    "{}{}",
                    if raw.base_126 {
                        AERIALS_126_BASE
                    } else {
                        AERIALS_116_BASE
                    },
                    raw.video_file
                );
                let thumbnail_url = format!("{}{}", THUMB_BASE, raw.thumb_file);
                let id = catalog_hash(raw.video_file.as_bytes());
                VideoPreset {
                    id,
                    name: raw.name,
                    display_name,
                    category: raw.category,
                    video_url,
                    thumbnail_url,
                }
            })
            .collect()
    })
}

pub fn find_video_preset(id: &str) -> Option<&'static VideoPreset> {
    video_catalog().iter().find(|preset| preset.id == id)
}

pub fn video_preset_cache_path(paths: &AppPaths, preset: &VideoPreset) -> PathBuf {
    paths.video_presets_dir().join(format!("{}.mov", preset.id))
}

pub fn video_thumbnail_cache_path(paths: &AppPaths, preset: &VideoPreset) -> PathBuf {
    paths.video_thumbs_dir().join(format!("{}.png", preset.id))
}

pub fn trusted_apple_aerial_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    matches!(rest.split('/').next(), Some("sylvan.apple.com"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_contains_all_156_unique_trusted_presets() {
        let catalog = video_catalog();
        assert_eq!(catalog.len(), 156);

        let mut ids = HashSet::new();
        let mut display_names = HashSet::new();
        let mut video_urls = HashSet::new();
        let mut categories = HashSet::new();

        for preset in catalog {
            assert!(ids.insert(preset.id.as_str()), "duplicate id {}", preset.id);
            assert!(
                display_names.insert(preset.display_name.as_str()),
                "duplicate display_name {}",
                preset.display_name
            );
            assert!(
                video_urls.insert(preset.video_url.as_str()),
                "duplicate video_url {}",
                preset.video_url
            );
            assert!(
                trusted_apple_aerial_url(&preset.video_url),
                "untrusted video_url {}",
                preset.video_url
            );
            assert!(
                trusted_apple_aerial_url(&preset.thumbnail_url),
                "untrusted thumbnail_url {}",
                preset.thumbnail_url
            );
            assert!(preset.video_url.ends_with(".mov"));
            assert!(preset.thumbnail_url.ends_with(".png"));
            categories.insert(preset.category);
        }

        assert_eq!(categories.len(), VideoCategory::ALL.len());
        assert!(find_video_preset(&catalog[0].id).is_some());
        assert!(!trusted_apple_aerial_url(
            "https://sylvan.apple.com.evil.example/a.mov"
        ));
        assert!(!trusted_apple_aerial_url("http://sylvan.apple.com/a.mov"));
    }
}
