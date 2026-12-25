// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What somebody wrote, as it was written, with the links in it to be tapped.
Txt {
    id: words
    property string written
    // Whether it may have links.
    property bool tappable: true
    readonly property bool linked: textFormat === Text.StyledText

    function show() {
        const marked = tappable ? App.linked(written) : "";
        // What was written is never read as markup, not for a moment either.
        if (marked === "")
            textFormat = Text.PlainText;
        text = marked || written;
        if (marked !== "")
            textFormat = Text.StyledText;
    }
    onWrittenChanged: show()
    onTappableChanged: show()
    onLinkActivated: link => App.openAddress(link)

    // A text takes the press on a link for itself, and nothing would be left
    // for holding the message under it, or for pulling and scrolling that. So
    // it gets none, and its links are tapped over it: a press that goes
    // somewhere else, or stays, is no tap. Handlers of its own would bring it
    // those of a finger again.
    Component.onCompleted: App.letThrough(words)
    Item {
        anchors.fill: parent
        TapHandler {
            enabled: words.linked
            onTapped: point => {
                const link = words.linkAt(point.position.x, point.position.y);
                if (link !== "")
                    words.linkActivated(link);
            }
        }
        HoverHandler {
            enabled: words.linked
            cursorShape: words.linkAt(point.position.x, point.position.y) !== "" ? Qt.PointingHandCursor : Qt.ArrowCursor
        }
    }
}
