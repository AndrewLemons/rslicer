# Builds Orca's libslic3r on its own, from the unmodified reference source, with everything FFF slicing does not need
# replaced by stubs/. Orca's own CMakeLists for libslic3r is reused, so the source list cannot drift.
cmake_minimum_required(VERSION 3.24)
project(rslicer-oracle C CXX OBJCXX)

set(ORCA "${CMAKE_CURRENT_SOURCE_DIR}/../../.reference/orca-v2.5.4")
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MODULE_PATH "${CMAKE_CURRENT_SOURCE_DIR}/cmake" "${ORCA}/cmake/modules")
set(CMAKE_FIND_PACKAGE_PREFER_CONFIG OFF)
add_compile_options(-fsigned-char -w)
add_compile_definitions(NDEBUG BOOST_NO_CXX98_FUNCTION_BASE _HAS_AUTO_PTR_ETC=0 BBL_RELEASE_TO_PUBLIC=1 UNICODE _UNICODE)

include("${ORCA}/version.inc")
set(SLIC3R_BUILD_ID "oracle")
set(SLIC3R_STATIC ON)
set(SLIC3R_PCH ON)
set(SLIC3R_CAD OFF)
function(encoding_check target)
endfunction()

set(Boost_USE_STATIC_LIBS ON)
cmake_policy(SET CMP0167 NEW)
find_package(Boost 1.84 CONFIG REQUIRED COMPONENTS
    system filesystem thread log log_setup locale regex chrono atomic date_time iostreams program_options nowide)
find_package(Eigen3 CONFIG REQUIRED)
find_package(TBB CONFIG REQUIRED)
find_package(ZLIB REQUIRED)
find_package(EXPAT REQUIRED)
find_package(PNG REQUIRED)
find_package(NLopt REQUIRED)
find_package(cereal CONFIG REQUIRED)
if(NOT TARGET cereal::cereal)
    add_library(cereal::cereal ALIAS cereal)
endif()
find_package(libnoise REQUIRED)

add_library(boost_headeronly INTERFACE)
target_compile_definitions(boost_headeronly INTERFACE BOOST_ASIO_DISABLE_KQUEUE)
target_include_directories(boost_headeronly SYSTEM INTERFACE ${Boost_INCLUDE_DIRS})
add_library(boost_libs INTERFACE)
target_link_libraries(boost_libs INTERFACE boost_headeronly ${Boost_LIBRARIES})

# Stand-ins for the packages that libslic3r's CMakeLists requires; cmake/ holds matching Find modules.
foreach(name opencv_world assimp::assimp draco::draco OpenSSL::Crypto)
    add_library(${name} INTERFACE IMPORTED GLOBAL)
endforeach()

include_directories(BEFORE "${CMAKE_CURRENT_SOURCE_DIR}/stubs/include")
include_directories("${ORCA}/src")
foreach(lib agg ankerl earcut fast_float nanosvg nlohmann Shiny admesh clipper2 glu-libtess libigl libnest2d mcut miniz
        qhull qoi semver)
    add_subdirectory("${ORCA}/deps_src/${lib}" "deps_src/${lib}" EXCLUDE_FROM_ALL)
endforeach()
add_subdirectory("${ORCA}/src/libslic3r" libslic3r EXCLUDE_FROM_ALL)

get_target_property(sources libslic3r SOURCES)
list(FILTER sources EXCLUDE REGEX
    "^(Format/(STEP|svg|AssimpImport|DRC)|TexturePainting|TextureToColor/.*|ObjColorUtils|SLA/Hollowing|OpenVDBUtils)\\.cpp$")
set_target_properties(libslic3r PROPERTIES SOURCES "${sources}")
foreach(property LINK_LIBRARIES INTERFACE_LINK_LIBRARIES)
    get_target_property(libraries libslic3r ${property})
    list(FILTER libraries EXCLUDE REGEX "TK[A-Z]|TKernel") # OpenCASCADE toolkits
    set_target_properties(libslic3r PROPERTIES ${property} "${libraries}")
endforeach()

# One object linked against everything: its command lines tell run.sh how to compile and link a snippet.
add_executable(probe probe.cpp stubs/stubs.cpp)
target_link_libraries(probe PRIVATE libslic3r libslic3r_cgal boost_libs TBB::tbb cereal::cereal Clipper2 qhull semver
    noise::noise nlohmann_json "-framework Foundation" "-framework ModelIO")
