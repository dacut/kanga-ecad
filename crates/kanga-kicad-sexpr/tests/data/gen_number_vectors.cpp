// Generates number_vectors.txt: reference outputs of KiCad's number formatting, produced with the
// same {fmt} library KiCad uses, for checking the Rust port in src/number.rs.
//
// Build and run (from this directory), pointing at the {fmt} headers in a KiCad checkout:
//
//   clang++ -std=c++20 -O2 -DFMT_HEADER_ONLY -I ../../../../../kicad/thirdparty/fmt/include \
//       gen_number_vectors.cpp -o /tmp/gen_number_vectors
//   /tmp/gen_number_vectors > number_vectors.txt
//
// Output lines:
//   d <hex bits of double> <FormatDouble2Str result>
//   u <internal units> <IU per unit> <FormatInternalUnits result>

#include <cinttypes>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <random>
#include <string>

#include <fmt/format.h>

// KiCad writes numbers (FormatDouble2Str in common/string_utils.cpp, and
// EDA_UNIT_UTILS::FormatInternalUnits in common/eda_units.cpp) with up to ten significant digits,
// except that nonzero values no larger than 1e-4 in magnitude are written in fixed notation with
// a given number of decimals (16 and 10 respectively), less trailing zeros and any trailing
// decimal point.
static std::string kicadNumber( double value, int smallDecimals )
{
    if( value == 0.0 || std::fabs( value ) > 1e-4 )
        return fmt::format( "{:.10g}", value );

    std::string text = fmt::format( "{:.{}f}", value, smallDecimals );
    text.erase( text.find_last_not_of( '0' ) + 1 );

    if( text.ends_with( '.' ) )
        text.pop_back();

    return text;
}

static std::string formatDouble2Str( double value )
{
    return kicadNumber( value, 16 );
}

static std::string formatInternalUnits( int value, double unitsPerUnit )
{
    return kicadNumber( value / unitsPerUnit, 10 );
}

static void emitDouble( double v )
{
    uint64_t bits;
    std::memcpy( &bits, &v, sizeof bits );
    std::printf( "d %016" PRIx64 " %s\n", bits, formatDouble2Str( v ).c_str() );
}

static void emitUnits( int iu, double scale )
{
    std::printf( "u %d %g %s\n", iu, scale, formatInternalUnits( iu, scale ).c_str() );
}

int main()
{
    std::mt19937_64 rng( 20261129 );

    const double edges[] = {
        0.0, -0.0, 1.0, -1.0, 0.5, 1.5, 2.5, 0.125, 0.375, 1e-4, -1e-4, 1.0000000001e-4,
        9.9999999999e-5, 1e-5, 2.5e-5, 1e-16, 5e-17, 4e-17, 1e-17, 1e-20, 1e-300, 5e-324,
        0.1, 0.2, 0.3, 1.27, 2.54, -2.54, 0.254, 1e9, 9999999999.0, 9999999999.4,
        9999999999.5, 9999999999.6, 1e10, 1e15, 1.5e15, 1e22, 1.7976931348623157e308,
        123456789.0123456789, 0.00012345678912345, 1234567890.5, 0.000100000000005,
        0.00010000000005, 3.14159265358979, 90.0, 180.0, -90.0, 359.9999999999,
        0.00001234567891234567,
    };

    for( double v : edges )
        emitDouble( v );

    // Typical values: board coordinates in mm (from nm), schematic coordinates (from 100 nm).
    std::uniform_int_distribution<int> coord( -500000000, 500000000 );

    for( int i = 0; i < 600; ++i )
        emitDouble( coord( rng ) / 1e6 );

    for( int i = 0; i < 300; ++i )
        emitDouble( coord( rng ) / 1e4 );

    // Small integers over small powers of ten produce exact-looking ties and short decimals.
    std::uniform_int_distribution<int> small( -100000, 100000 );
    std::uniform_int_distribution<int> pow10( 0, 9 );

    for( int i = 0; i < 500; ++i )
        emitDouble( small( rng ) / std::pow( 10.0, pow10( rng ) ) );

    // Exact binary ties at various decimal positions.
    std::uniform_int_distribution<int> shift( 1, 40 );

    for( int i = 0; i < 300; ++i )
        emitDouble( small( rng ) / std::ldexp( 1.0, shift( rng ) ) );

    // Arbitrary magnitudes.
    std::uniform_real_distribution<double> mantissa( 1.0, 10.0 );
    std::uniform_int_distribution<int>     exponent( -25, 25 );
    std::bernoulli_distribution            negative( 0.5 );

    for( int i = 0; i < 800; ++i )
    {
        double v = mantissa( rng ) * std::pow( 10.0, exponent( rng ) );
        emitDouble( negative( rng ) ? -v : v );
    }

    // Internal units at each of KiCad's scales.
    const double scales[] = { 1e6, 1e4, 1e3, 1e5, 1.0 };
    std::uniform_int_distribution<int> anyInt( INT32_MIN, INT32_MAX );

    for( double scale : scales )
    {
        for( int iu : { 0, 1, -1, 5, 50, 99, 100, 101, 1000, 1270, 2540, 25400, INT32_MAX, INT32_MIN } )
            emitUnits( iu, scale );

        for( int i = 0; i < 200; ++i )
            emitUnits( coord( rng ), scale );

        for( int i = 0; i < 50; ++i )
            emitUnits( small( rng ), scale );

        for( int i = 0; i < 50; ++i )
            emitUnits( anyInt( rng ), scale );
    }

    return 0;
}
