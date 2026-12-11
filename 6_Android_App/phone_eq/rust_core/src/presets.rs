//! Встроенные пресеты под наушники. Пресет меняет только «тональность» (10 полос + бас + верха):
//! коррекция AutoEq, баланс, предусиление и лимитер профиля сохраняются (это делает Kotlin).

use crate::curve::{BANDS, BASS_DEFAULT_HZ, TREBLE_DEFAULT_HZ};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub bands: [f64; BANDS],
    pub bass_db: f64,
    pub bass_hz: f64,
    pub treble_db: f64,
    pub treble_hz: f64,
}

const fn p(id: &'static str, name: &'static str, hint: &'static str, bands: [f64; BANDS], bass_db: f64, bass_hz: f64, treble_db: f64) -> Preset {
    Preset { id, name, hint, bands, bass_db, bass_hz, treble_db, treble_hz: TREBLE_DEFAULT_HZ }
}

pub fn builtin() -> Vec<Preset> {
    vec![
        p("flat", "Ровно", "Без окраски (коррекция AutoEq остаётся)", [0.0; BANDS], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("bass", "Бас-буст", "Саб и панч без гудения середины", [3.0, 4.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 4.0, 100.0, 0.0),
        p("megabass", "Мега-бас", "Трясёт. На дешёвых вкладышах может бубнить", [4.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 6.0, 90.0, 0.0),
        p("warm", "Тёплый", "Мягкий низ и спокойные верха: долго слушать без усталости", [2.0, 3.0, 2.0, 1.0, 0.0, 0.0, -1.0, -1.0, -2.0, -2.0], 2.0, 105.0, 0.0),
        p("fun", "V-образный", "«Развлекательный» звук: бас и блеск, середина чуть глубже", [4.0, 4.0, 2.0, 0.0, -2.0, -2.0, 0.0, 2.0, 4.0, 4.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("clarity", "Детальность", "Больше воздуха и микродеталей", [0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 2.0, 3.0, 2.0], 0.0, BASS_DEFAULT_HZ, 2.0),
        p("vocal", "Вокал", "Голос впереди, меньше гула", [-2.0, -2.0, -1.0, 0.0, 2.0, 3.0, 3.0, 2.0, 0.0, -1.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("hiphop", "Хип-хоп", "Жирные 808 и чёткий рэп", [5.0, 5.0, 3.0, 1.0, -1.0, -1.0, 1.0, 1.0, 2.0, 2.0], 4.0, 80.0, 0.0),
        p("edm", "Электро", "Бочка, саб и яркие синты", [5.0, 5.0, 3.0, 0.0, -1.0, 0.0, 1.0, 2.0, 3.0, 3.0], 3.0, 90.0, 0.0),
        p("rock", "Рок", "Гитары и барабаны с панчем", [3.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 3.0, 4.0, 3.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("pop", "Поп", "Тёплая середина и аккуратный блеск", [-1.0, 1.0, 3.0, 3.0, 1.0, -1.0, -1.0, 0.0, 1.0, 1.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("jazz", "Джаз", "Натуральные инструменты и воздух зала", [2.0, 2.0, 1.0, 1.0, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("classic", "Классика", "Широкая сцена, без окраски в середине", [3.0, 2.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 2.0, 3.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("gaming", "Игры (шаги)", "Слышно шаги и перезарядку, взрывы не глушат", [-3.0, -2.0, -1.0, 0.0, 0.0, 1.0, 3.0, 4.0, 3.0, 1.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("podcast", "Подкаст", "Речь разборчиво даже в метро", [-4.0, -3.0, -1.0, 0.0, 2.0, 3.0, 3.0, 2.0, 0.0, -2.0], 0.0, BASS_DEFAULT_HZ, 0.0),
        p("night", "Тихая громкость", "Компенсация Флетчера–Мансона: на малой громкости низ и верх не пропадают", [4.0, 3.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0], 0.0, BASS_DEFAULT_HZ, 0.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::{plan, EqSettings, PointCurve};

    #[test]
    fn presets_are_unique_valid_and_clip_safe() {
        let ps = builtin();
        assert!(ps.len() >= 15);
        let mut ids: Vec<_> = ps.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ps.len());
        assert!(ps[0].bands.iter().all(|b| *b == 0.0));
        for p in &ps {
            let s = EqSettings { bands: p.bands, bass_db: p.bass_db, bass_hz: p.bass_hz, treble_db: p.treble_db, treble_hz: p.treble_hz, ..Default::default() };
            assert_eq!(s.sanitized(), s, "{} вне диапазона", p.id);
            let pl = plan(&s, &PointCurve::default(), 64, 128);
            assert!(pl.curve_db.iter().all(|d| *d <= 0.011), "{}: авто-запас должен держать АЧХ ≤ 0 дБ", p.id);
            assert!(pl.peak_db < 13.0, "{}: подъём {}", p.id, pl.peak_db);
        }
    }
}
