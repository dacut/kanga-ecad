// Generates json_vectors.txt: how nlohmann::json (the library KiCad uses) formats doubles, for
// checking src/number.rs.
//
// Build and run from this directory, pointing at the nlohmann headers in a KiCad checkout:
//
//   clang++ -std=c++20 -O2 -I ../../../../../kicad/thirdparty/nlohmann_json gen_json_vectors.cpp \
//       -o /tmp/gen_json_vectors
//   /tmp/gen_json_vectors > json_vectors.txt
//
// Each line: <hex bits of double> <nlohmann dump>

#include <cinttypes>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <random>

#include <nlohmann/json.hpp>

static void emit( double v )
{
    uint64_t bits;
    std::memcpy( &bits, &v, sizeof bits );
    std::printf( "%016" PRIx64 " %s\n", bits, nlohmann::json( v ).dump().c_str() );
}

int main()
{
    std::mt19937_64 rng( 20261129 );

    const double edges[] = { 0.0, -0.0, 1.0, -1.0, 0.5, 0.05, 0.1, 0.2, 0.3, 1e-4, 1e-5, 1.5e-5,
                             123.456, 1e14, 1e15, 1e16, 9007199254740993.0, 1e21, 1e100, 1e-300,
                             5e-324, 1.7976931348623157e308, 2.2250738585072014e-308, 0.254, 1.27,
                             2.54, 0.1524, 0.0254, 1.6, 100.0, 1234567.0, 0.15, 0.8, 0.35 };

    for( double v : edges )
        emit( v );

    // Values like those in project files: lengths in mm, angles, ratios.
    std::uniform_int_distribution<int> small( -1000000, 1000000 );
    std::uniform_int_distribution<int> pow10( 0, 8 );

    for( int i = 0; i < 1500; ++i )
        emit( small( rng ) / std::pow( 10.0, pow10( rng ) ) );

    // Arbitrary magnitudes and bit patterns.
    std::uniform_real_distribution<double> mantissa( 1.0, 10.0 );
    std::uniform_int_distribution<int>     exponent( -30, 30 );

    for( int i = 0; i < 1500; ++i )
        emit( mantissa( rng ) * std::pow( 10.0, exponent( rng ) ) );

    std::uniform_int_distribution<uint64_t> anyBits;

    for( int i = 0; i < 1500; ++i )
    {
        uint64_t bits = anyBits( rng );
        double   v;
        std::memcpy( &v, &bits, sizeof v );

        if( std::isfinite( v ) )
            emit( v );
    }

    return 0;
}
