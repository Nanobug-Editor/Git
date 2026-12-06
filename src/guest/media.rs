//! Exact immutable image bytes and explicit non-text identities for comparison panes.
use super::*;

pub(super) fn image_path(path:&str)->bool{
    path.rsplit('.').next().is_some_and(|extension|matches!(extension.to_ascii_lowercase().as_str(),"png"|"jpg"|"jpeg"|"gif"|"webp"|"bmp"|"ico"|"tif"|"tiff"|"svg"))
}

pub(super) fn image(version:&TextVersion,path:&str)->Option<panel::ImageDocument>{
    (version.exists && image_path(path) && version.mode!="120000").then(||panel::ImageDocument{
        bytes:version.binary.clone().unwrap_or_else(||version.text.as_bytes().to_vec()),
        format:if path.to_ascii_lowercase().ends_with(".svg"){"svg"}else{"raster"}.into()})
}

pub(super) fn title(title:&str,version:Option<&TextVersion>,path:&str)->String{
    match version {
        Some(version) if !version.exists=>format!("{title} · 文件不存在"),
        Some(version) if version.mode=="120000"=>format!("{title} · 符号链接（只读）"),
        Some(_) if image_path(path)=>format!("{title} · 图片（只读）"),
        Some(version) if version.binary.is_some()=>format!("{title} · 二进制（{} 字节）",version.binary.as_ref().unwrap().len()),
        _=>title.into(),
    }
}
