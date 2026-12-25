# SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
cmake_minimum_required(VERSION 3.22)

# One version for the whole program: the one of the Rust workspace.
get_filename_component(TOP "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
file(STRINGS "${TOP}/Cargo.toml" version_line REGEX "^version = " LIMIT_COUNT 1)
string(REGEX REPLACE ".*\"(.*)\".*" "\\1" CONFLUENCE_VERSION "${version_line}")

project(confluence-qt VERSION "${CONFLUENCE_VERSION}" LANGUAGES CXX)

if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE RelWithDebInfo)
endif()
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(Qt6 6.8 REQUIRED COMPONENTS Core Gui Widgets Qml Quick Network DBus Svg Multimedia)
find_package(Python3 REQUIRED COMPONENTS Interpreter)
# The camera of a video call.
find_package(PkgConfig REQUIRED)
pkg_check_modules(GST REQUIRED IMPORTED_TARGET gstreamer-1.0 gstreamer-app-1.0 gstreamer-video-1.0)
qt_standard_project_setup(REQUIRES 6.8)
include(GNUInstallDirs)

# The texts come from the table of the GTK interface, plus texts.json.
set(TEXTS "${CMAKE_CURRENT_BINARY_DIR}/texts.json")
set(I18N "${TOP}/crates/confluence-app/src/i18n.rs")
file(GLOB TEXT_USERS CONFIGURE_DEPENDS qml/*.qml src/*.cpp src/*.h)
add_custom_command(
    OUTPUT "${TEXTS}"
    COMMAND Python3::Interpreter "${CMAKE_CURRENT_SOURCE_DIR}/tools/texts.py" --strict "${TEXTS}" "${I18N}"
            "${CMAKE_CURRENT_SOURCE_DIR}/texts.json" "${CMAKE_CURRENT_SOURCE_DIR}/qml" "${CMAKE_CURRENT_SOURCE_DIR}/src"
    DEPENDS tools/texts.py texts.json "${I18N}" ${TEXT_USERS}
    VERBATIM)

# The table of networks is a copy of the one of the core.
set(NETWORKS "${CMAKE_CURRENT_BINARY_DIR}/networks.stamp")
set(CORE_NETWORKS "${TOP}/crates/confluence-core/src/network.rs")
set(NETWORK_ICONS "${TOP}/data/icons/hicolor/symbolic/apps")
add_custom_command(
    OUTPUT "${NETWORKS}"
    COMMAND Python3::Interpreter "${CMAKE_CURRENT_SOURCE_DIR}/tools/networks.py" "${CORE_NETWORKS}"
            "${CMAKE_CURRENT_SOURCE_DIR}/src/Networks.cpp" "${NETWORK_ICONS}" "${NETWORKS}"
    DEPENDS tools/networks.py src/Networks.cpp "${CORE_NETWORKS}" "${NETWORK_ICONS}"
    VERBATIM)
add_custom_target(networks-in-step DEPENDS "${NETWORKS}")

# Everything but main.cpp, compiled once for the program and its tests.
file(GLOB SOURCES CONFIGURE_DEPENDS src/*.cpp src/*.h)
list(REMOVE_ITEM SOURCES "${CMAKE_CURRENT_SOURCE_DIR}/src/main.cpp")
qt_add_library(confluence-parts OBJECT ${SOURCES})
add_dependencies(confluence-parts networks-in-step)
target_compile_definitions(confluence-parts PUBLIC CONFLUENCE_VERSION="${CONFLUENCE_VERSION}" QT_NO_KEYWORDS)
target_compile_options(confluence-parts PUBLIC -Wall -Wextra)
target_include_directories(confluence-parts PUBLIC src)
target_link_libraries(confluence-parts PUBLIC Qt6::Core Qt6::Gui Qt6::Widgets Qt6::Qml Qt6::Quick
    Qt6::Network Qt6::DBus Qt6::Svg Qt6::Multimedia PkgConfig::GST)

qt_add_executable(confluence-qt src/main.cpp)
target_link_libraries(confluence-qt PRIVATE confluence-parts)

file(GLOB QML_FILES RELATIVE "${CMAKE_CURRENT_SOURCE_DIR}" CONFIGURE_DEPENDS qml/*.qml)
foreach(file IN LISTS QML_FILES)
    get_filename_component(name "${file}" NAME)
    set_source_files_properties("${file}" PROPERTIES QT_RESOURCE_ALIAS "${name}")
endforeach()
set_source_files_properties(qml/Ui.qml qml/Pack.qml qml/Acts.qml qml/ChatMenu.qml PROPERTIES QT_QML_SINGLETON_TYPE TRUE)
qt_add_qml_module(confluence-qt URI ConfluenceUi VERSION 1.0 NO_PLUGIN QML_FILES ${QML_FILES})

file(GLOB ICONS CONFIGURE_DEPENDS icons/*.svg "${TOP}/data/icons/hicolor/symbolic/apps/*.svg" "${TOP}/data/icons/*.svg")
foreach(file IN LISTS ICONS)
    get_filename_component(name "${file}" NAME)
    set_source_files_properties("${file}" PROPERTIES QT_RESOURCE_ALIAS "${name}")
endforeach()
qt_add_resources(confluence-qt icons PREFIX /icons FILES ${ICONS})
set_source_files_properties("${TEXTS}" PROPERTIES QT_RESOURCE_ALIAS texts.json)
qt_add_resources(confluence-qt texts PREFIX / FILES "${TEXTS}")
qt_add_resources(confluence-qt emoji PREFIX / FILES emoji.txt)

install(TARGETS confluence-qt RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}")

# ctest runs each file of tests/ as a test of its name.
option(BUILD_TESTING "Build the tests, which are not installed" ON)
if(BUILD_TESTING)
    enable_testing()
    find_package(Qt6 6.8 REQUIRED COMPONENTS Test)
    file(GLOB TESTS CONFIGURE_DEPENDS tests/*.cpp)
    qt_add_executable(confluence-qt-tests ${TESTS} tests/Peer.h tests/Tests.h)
    qt_add_resources(confluence-qt-tests test-texts PREFIX / FILES "${TEXTS}")
    qt_add_resources(confluence-qt-tests test-emoji PREFIX / FILES emoji.txt)
    target_link_libraries(confluence-qt-tests PRIVATE confluence-parts Qt6::Test)
    pkg_get_variable(GST_PLUGINS gstreamer-1.0 pluginsdir)
    target_compile_definitions(confluence-qt-tests PRIVATE CONFLUENCE_GST_PLUGINS="${GST_PLUGINS}")
    list(REMOVE_ITEM TESTS "${CMAKE_CURRENT_SOURCE_DIR}/tests/main.cpp")
    foreach(file IN LISTS TESTS)
        get_filename_component(name "${file}" NAME_WE)
        add_test(NAME ${name} COMMAND confluence-qt-tests ${name})
        set_tests_properties(${name} PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;LC_ALL=;LC_MESSAGES=;LANG=es_MX.UTF-8" TIMEOUT 180)
    endforeach()
    # The language is chosen once per run.
    add_test(NAME texts-english COMMAND confluence-qt-tests texts)
    set_tests_properties(texts-english PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;LC_ALL=;LC_MESSAGES=;LANG=en_US.UTF-8" TIMEOUT 60)
endif()
