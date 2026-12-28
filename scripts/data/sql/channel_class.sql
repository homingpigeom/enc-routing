-- channel_class(objnam, inform, drval1): what a charted fairway or dredged
-- area is for, from the chart text, the name and the dredged depth.
-- src/channel_class.rs prices each class.
--
--   ship         Ship channels and safety fairways.
--   small_craft  Intracoastal Waterway, small craft and marina channels.
--   none         Not a route: turning basins, anchorage basins, and the rough
--                fairway outlines of overview charts.
--   general      Everything else.
--
-- The first matching rule wins. The order matters: some Intracoastal Waterway
-- sections are named "... to Corpus Christi Ship Channel", and "Anchorage
-- Channel" is a channel.

CREATE OR REPLACE FUNCTION channel_class(objnam text, inform text, drval1 double precision)
RETURNS text AS $fn$
DECLARE
    -- Dredged this deep or deeper: maintained for ships.
    ship_depth_m constant double precision := 8.0;
BEGIN
    IF inform ~* 'safety fairway|33 ?CFR ?166' THEN
        RETURN 'ship';
    END IF;
    IF inform ~* 'features.*omitted' THEN
        RETURN 'none';
    END IF;
    IF objnam ~* 'intracoastal|small craft|small boat|marina'
       AND objnam !~* 'commercial' THEN
        RETURN 'small_craft';
    END IF;
    IF objnam ~* 'ship channel|deep draft|deep water' THEN
        RETURN 'ship';
    END IF;
    IF objnam ~* 'turning basin'
       OR (objnam ~* 'anchorage' AND objnam !~* 'channel|port of anchorage') THEN
        RETURN 'none';
    END IF;
    IF drval1 >= ship_depth_m THEN
        RETURN 'ship';
    END IF;
    RETURN 'general';
END
$fn$ LANGUAGE plpgsql IMMUTABLE;
