use rng::Random;

pub fn mix<R: Random>(random: &mut R) -> u32 {
    random.a() + random.b() + random.c() + random.d() + random.e() + random.f() + random.g() + random.h() + random.i()
}
